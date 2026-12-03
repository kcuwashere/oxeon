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
//! - structs, enums and tuples (of the above, and of each other) by value:
//!   built, copied, passed to and returned from functions, and read and
//!   written field by field, in linear memory (see `layout` and `emit`);
//! - references (`&`, `&mut`), which are pointers into linear memory;
//! - `match`, `if let`, `while let` and `let ... else`, with literal, range,
//!   variant, struct, tuple, `|` and binding patterns and guards;
//! - methods, with `self`, `&self` or `&mut self`;
//! - generic functions, methods, structs and enums: each function is
//!   compiled once per set of type arguments it's called with
//!   (monomorphization), starting from the non-generic functions;
//! - Bevy systems: functions taking only `Res`, `ResMut` and `Query`
//!   parameters, described by [`SystemInfo`] so the host can call them.
//!
//! A function that needs anything else is skipped with a note saying why,
//! and so are functions that call it; the rest of the module is still
//! produced.
//!
//! # System calling convention
//!
//! The module exports its memory as `memory`, and the global
//! `oxeon_data_base`: where the host may put data (the stack sits below it,
//! growing down from there). Before calling a system, the host copies the
//! data into memory from that address and passes, for each parameter in
//! order:
//! - `Res<T>` / `ResMut<T>`: one `i32`, a pointer to a `T`;
//! - `Query<..>`: two `i32`s, a pointer to the first row and the row
//!   count. Each row holds the query's components at the offsets in
//!   [`SystemParam::Query`].
//!
//! Afterwards the host copies back what the system may have changed
//! (`ResMut`, and `&mut` query components).

use oxeon_types::fast::{HashMap, HashSet};
use std::cell::RefCell;

mod emit;
mod layout;

use layout::{Class, LayoutCx};
use oxeon_diagnostics::Diagnostic;
use oxeon_mir::adt::lower_ty;
use oxeon_mir::build::def_named;
use oxeon_syntax::ast::{self, ExprKind, PatKind};
use oxeon_types::{DefId, DefKind, FloatTy, IntTy, Resolution, Ty, TypeckResults};
use wasm_encoder::{
    CodeSection, ConstExpr, ElementSection, Elements, EntityType, ExportKind, ExportSection,
    FunctionSection, GlobalSection, GlobalType, ImportSection, MemorySection, MemoryType, Module,
    RefType, TableSection, TableType, TypeSection, ValType,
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
    /// The types `oxeon.insert`, `oxeon.write` and the resource imports
    /// refer to, by index.
    pub command_components: Vec<String>,
    /// What each `oxeon.log` call fills in, by the site index it passes.
    pub log_sites: Vec<oxeon_syntax::format::Site>,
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
    /// `f32`, `u8`, `bool`, ..., or the name of a struct with its own
    /// [`Layout`] (`Vec3` in `Transform`).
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
    /// The mod's systems this one runs after, from `chain`, `before` and
    /// `after` in `plugin`'s `add_systems` calls. Systems with no order
    /// between them run in either order, or at the same time, as in Bevy.
    pub after: Vec<String>,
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
        /// Components entities must have (`With<T>`) or lack (`Without<T>`).
        with: Vec<String>,
        without: Vec<String>,
        /// Components that must have changed (`Changed<T>`) or been added
        /// (`Added<T>`) since the system last ran.
        changed: Vec<String>,
        added: Vec<String>,
    },
    /// `Commands`: a pointer the system doesn't use (commands go through
    /// the `oxeon` imports).
    Commands,
    /// `MessageReader<M>`: the messages of type `ty` sent since the system
    /// last ran, passed like a query's rows (`row_size` bytes each).
    Messages {
        ty: String,
        row_size: u32,
    },
    /// `MessageWriter<M>`: a pointer the system doesn't use (messages go
    /// through `oxeon.write`).
    MessageWriter {
        ty: String,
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
        Ty::Ref(_, inner) if matches!(inner.as_ref(), Ty::Adt(d, _) if layouts.contains_key(d)) => {
            POINTER
        }
        // A function item has no runtime value: calling it is a direct call.
        Ty::Unit | Ty::Never | Ty::FnDef(..) => return Ok(None),
        // A `fn` pointer: an index into the function table.
        Ty::FnPtr(..) => Scalar::I32 {
            signed: false,
            bits: 32,
        },
        Ty::Unknown => return Err("uses a type that isn't known yet".to_owned()),
        other => return Err(format!("uses `{}`", other.display(res))),
    }))
}

fn align_to(offset: u32, align: u32) -> u32 {
    offset.div_ceil(align.max(1)) * align.max(1)
}

/// Generates a module from a type-checked file. Its first `own_len` bytes
/// are the mod's own source, and the rest the prelude: the prelude's
/// functions are compiled only when something calls them, and never
/// exported.
pub fn generate(
    file: &ast::SourceFile,
    res: &Resolution,
    types: &TypeckResults,
    own_len: usize,
) -> Output {
    let cx = oxeon_mir::Context::new(file, res, types);
    generate_with(&cx, file, res, types, own_len)
}

/// How a module is generated.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CodegenOptions {
    /// Memory from a free-list allocator that reuses what's freed, kept
    /// from call to call (for a program that runs for long), in place of
    /// the per-call arena. The module exports it as `oxeon_alloc`, for the
    /// host to put things in its memory, and the host doesn't reset its
    /// heap between calls.
    pub free_list: bool,
}

/// [`generate`], with the MIR context the borrow checker already built.
pub fn generate_with(
    cx: &oxeon_mir::Context,
    file: &ast::SourceFile,
    res: &Resolution,
    types: &TypeckResults,
    own_len: usize,
) -> Output {
    generate_with_options(cx, file, res, types, own_len, CodegenOptions::default())
}

/// [`generate_with`], with options.
pub fn generate_with_options(
    cx: &oxeon_mir::Context,
    file: &ast::SourceFile,
    res: &Resolution,
    types: &TypeckResults,
    own_len: usize,
    options: CodegenOptions,
) -> Output {
    let mut layouts = Layouts::default();
    collect_layouts(&file.items, res, &mut layouts);
    let lcx = LayoutCx::new(res, &cx.adts, &types.closures);
    let fns_cx = FnsCx {
        res,
        types,
        own_len,
        layouts: &layouts,
        lcx: &lcx,
    };
    let own = |c: &Candidate| {
        c.item
            .is_none_or(|f| (f.sig.name.span.start as usize) < own_len)
    };
    let mut candidates = Vec::new();
    let mut generic_fns = HashMap::default();
    collect_fns(&file.items, "", &fns_cx, &mut candidates, &mut generic_fns);
    let schedules = schedules(&file.items, res);

    // Compile the ordinary functions, and each generic instance a call needs
    // (found while compiling, so the list grows). When something fails, drop
    // it (and, on the next round, its callers) and start over, until
    // nothing fails.
    let mut skipped: HashMap<Key, String> = HashMap::default();
    let (bodies, compiled, imports, command_components, log_sites, table, indirect_types, strings) = loop {
        let calls = RefCell::new(Instances {
            res,
            own_len,
            free_list: options.free_list,
            keys: Vec::new(),
            index: HashMap::default(),
            generic: generic_fns.keys().copied().collect(),
            on_demand: candidates
                .iter()
                .filter(|c| !own(c))
                .map(|c| c.def)
                .collect(),
            skipped: skipped.clone(),
            imports: Vec::new(),
            components: Vec::new(),
            log_sites: Vec::new(),
            host_layouts: layouts.keys().copied().collect(),
            types,
            traits: &cx.traits,
            vtables: HashMap::default(),
            table: Vec::new(),
            indirect_types: Vec::new(),
            strings: Vec::new(),
            string_addrs: HashMap::default(),
        });
        for c in candidates.iter().filter(|c| own(c)) {
            let key = (Callee::Fn(c.def), Vec::new());
            // A system with parameters returning a `Result` is only ever a
            // system: nothing else can pass it a `Query`.
            let only_a_system = c.fallible_system.as_ref().is_some_and(|p| !p.is_empty());
            if !skipped.contains_key(&key) && !only_a_system {
                calls.borrow_mut().add(key);
            }
            // A system returning a `Result` (one without parameters only
            // when `plugin` adds it).
            if let Some(params) = &c.fallible_system
                && (!params.is_empty()
                    || c.export_name == "main"
                    || schedules
                        .as_ref()
                        .is_some_and(|map| map.contains_key(&c.export_name)))
            {
                let key = (Callee::System(c.def), Vec::new());
                if !skipped.contains_key(&key) {
                    calls.borrow_mut().add(key);
                }
            }
        }
        // Under the free-list allocator, the host allocates through it.
        let host_alloc = res.lang(oxeon_types::LangItem::HostAlloc);
        if options.free_list
            && let Some(def) = host_alloc
        {
            let key = (Callee::Fn(def), Vec::new());
            if !skipped.contains_key(&key) && !calls.borrow().index.contains_key(&key) {
                calls.borrow_mut().add(key);
            }
        }
        let mut bodies = Vec::new();
        let mut compiled = Vec::new();
        let mut failed = false;
        let mut i = 0;
        while i < calls.borrow().keys.len() {
            let key = calls.borrow().keys[i].clone();
            i += 1;
            let candidate = match key.0 {
                Callee::Closure(id) => closure_candidate(id, &key.1, types, &lcx),
                Callee::ClosurePointer(id) => {
                    closure_candidate(id, &key.1, types, &lcx).map(|mut c| {
                        c.params[0].1 = ParamRepr::None;
                        c.export_name = format!("{} as fn", c.export_name);
                        c
                    })
                }
                Callee::System(def) => {
                    let mut c = candidates
                        .iter()
                        .find(|c| c.def == def)
                        .expect("systems are candidates")
                        .clone();
                    c.system = c.fallible_system.take();
                    // A program's `main` isn't a system: it's called as one
                    // is, and reports its `Err` to whoever runs it.
                    let added = schedules
                        .as_ref()
                        .is_some_and(|map| map.contains_key(&c.export_name));
                    if c.export_name == "main" && c.params.is_empty() && !added {
                        c.system = None;
                    }
                    c.ret = RetRepr::None;
                    c.reports_err = true;
                    Ok(c)
                }
                Callee::Fn(def) | Callee::Tracked(def, _) => match generic_fns.get(&def) {
                    Some(g) => {
                        let subst: HashMap<DefId, Ty> = g
                            .params
                            .iter()
                            .copied()
                            .zip(key.1.iter().cloned())
                            .collect();
                        candidate(g.item, &g.prefix, res, types, &layouts, &lcx, &subst).map(
                            |mut c| {
                                let tys: Vec<String> =
                                    key.1.iter().map(|t| t.display(res)).collect();
                                c.export_name = format!("{}::<{}>", c.export_name, tys.join(", "));
                                c.type_args = key.1.clone();
                                c
                            },
                        )
                    }
                    None => Ok(candidates
                        .iter()
                        .find(|c| c.def == def)
                        .expect("ordinary functions are candidates")
                        .clone()),
                },
            };
            // A `#[track_caller]` instance: its call site, for its panics,
            // and a name of its own.
            let caller = match key.0 {
                Callee::Tracked(_, at) => Some(at),
                _ => None,
            };
            let candidate = candidate.map(|mut c| {
                if let Some(at) = caller {
                    c.export_name = format!("{} @{}", c.export_name, at.start);
                }
                c
            });
            match candidate.and_then(|c| compile_fn(&c, cx, &lcx, &calls, caller).map(|f| (c, f))) {
                Ok((c, f)) => {
                    compiled.push(c);
                    bodies.push(f);
                }
                Err(reason) => {
                    // For working on the compiler and the library: every
                    // function left out, and why (only the program's own
                    // are reported otherwise).
                    #[cfg(not(target_arch = "wasm32"))]
                    if std::env::var_os("OXEON_DEBUG_SKIPS").is_some() {
                        let name = match &key.0 {
                            Callee::Fn(d) | Callee::System(d) | Callee::Tracked(d, _) => {
                                res.def(*d).name.clone()
                            }
                            Callee::Closure(id) | Callee::ClosurePointer(id) => {
                                format!("closure {id}")
                            }
                        };
                        eprintln!("skipped `{name}` {:?}: {reason}", key.1);
                    }
                    skipped.insert(key, reason);
                    failed = true;
                }
            }
        }
        if !failed {
            let calls = calls.into_inner();
            break (
                bodies,
                compiled,
                calls.imports,
                calls.components,
                calls.log_sites,
                calls.table,
                calls.indirect_types,
                calls.strings,
            );
        }
    };

    let mut module = Module::new();
    let mut type_section = TypeSection::new();
    let mut func_section = FunctionSection::new();
    let mut memory_section = MemorySection::new();
    let mut export_section = ExportSection::new();
    let mut code_section = CodeSection::new();
    let mut signatures: Vec<(Vec<ValType>, Vec<ValType>)> = Vec::new();
    let mut type_of =
        |params: Vec<ValType>, results: Vec<ValType>, types: &mut TypeSection| match signatures
            .iter()
            .position(|(p, r)| *p == params && *r == results)
        {
            Some(t) => t as u32,
            None => {
                types.ty().function(params.clone(), results.clone());
                signatures.push((params, results));
                signatures.len() as u32 - 1
            }
        };
    // Host functions, imported from `oxeon` (only those used), and a
    // program's WASI functions.
    let mut import_section = ImportSection::new();
    for name in &imports {
        if let Some(wasi) = name.strip_prefix("wasi:") {
            let (params, results) = wasi_signature(wasi).expect("checked when called");
            let t = type_of(params, results, &mut type_section);
            import_section.import(oxeon_runtime_wasi_module(), wasi, EntityType::Function(t));
            continue;
        }
        let (params, results) = match *name {
            "spawn" => (vec![], vec![ValType::I64]),
            // entity, component index, address, size
            "insert" => (
                vec![ValType::I64, ValType::I32, ValType::I32, ValType::I32],
                vec![],
            ),
            "despawn" => (vec![ValType::I64], vec![]),
            // type index, address, size
            "write" | "insert_resource" => (vec![ValType::I32, ValType::I32, ValType::I32], vec![]),
            // type index
            "init_resource" => (vec![ValType::I32], vec![]),
            // 64 random bits
            "random" => (vec![], vec![ValType::I64]),
            // kind, value bits
            "log_arg" => (vec![ValType::I32, ValType::I64], vec![]),
            // site index
            "log" | "panic" => (vec![ValType::I32], vec![]),
            // the allocation's size
            "out_of_memory" => (vec![ValType::I32], vec![]),
            // the exit code
            "exit" => (vec![ValType::I32], vec![]),
            // table slot, environment; whether it returned (not panicked)
            "catch" => (vec![ValType::I32, ValType::I32], vec![ValType::I32]),
            // site index; the text's address and length
            "format" => (vec![ValType::I32], vec![ValType::I64]),
            // the caught panic's message: its address, length and kind
            "panic_message" => (vec![], vec![ValType::I64]),
            "log_save" | "log_restore" => (vec![], vec![]),
            _ => unreachable!("emit only imports these"),
        };
        let t = type_of(params, results, &mut type_section);
        import_section.import("oxeon", name, EntityType::Function(t));
    }
    let n_imports = imports.len() as u32;
    // The types of indirect (`dyn`) calls, by provisional index.
    let indirect: Vec<u32> = indirect_types
        .into_iter()
        .map(|(p, r)| type_of(p, r, &mut type_section))
        .collect();
    // (Two impls' methods of a name, `eq` of `PartialEq` and of
    // `PartialEq<str>`: the second is `Type::eq#2`.)
    let mut exported: HashMap<&str, usize> = HashMap::default();
    for (i, (c, body)) in compiled.iter().zip(&bodies).enumerate() {
        let params = c.wasm_params();
        let results: Vec<ValType> = match c.ret {
            RetRepr::Value(s) => vec![s.val_type()],
            RetRepr::None | RetRepr::Memory => Vec::new(),
        };
        let type_index = type_of(params, results, &mut type_section);
        func_section.function(type_index);
        if c.exported() && own(c) {
            let seen = exported.entry(&c.export_name).or_default();
            *seen += 1;
            let name = match *seen {
                1 => c.export_name.clone(),
                n => format!("{}#{n}", c.export_name),
            };
            export_section.export(&name, ExportKind::Func, i as u32 + n_imports);
        }
        if options.free_list && Some(c.def) == res.lang(oxeon_types::LangItem::HostAlloc) {
            export_section.export("oxeon_alloc", ExportKind::Func, i as u32 + n_imports);
        }
        code_section.function(&body.finish(n_imports, &indirect));
    }
    // What `oxeon.catch` calls: the closure in a table slot, with its
    // environment.
    if imports.contains(&"catch") {
        let type_index = type_of(vec![ValType::I32, ValType::I32], vec![], &mut type_section);
        func_section.function(type_index);
        let index = compiled.len() as u32 + n_imports;
        export_section.export("oxeon_call", ExportKind::Func, index);
        let body_type = type_of(vec![ValType::I32], vec![], &mut type_section);
        let mut f = wasm_encoder::Function::new([]);
        f.instruction(&wasm_encoder::Instruction::LocalGet(1));
        f.instruction(&wasm_encoder::Instruction::LocalGet(0));
        f.instruction(&wasm_encoder::Instruction::CallIndirect {
            type_index: body_type,
            table_index: 0,
        });
        f.instruction(&wasm_encoder::Instruction::End);
        code_section.function(&f);
    }
    // The stack takes the first 1 MiB (as Rust's on wasm32), growing down
    // from its end; string literals come after it, then the host's data. The host grows memory
    // when it needs more room.
    let data_base = (STACK_TOP + strings.len() as u32).div_ceil(16) * 16;
    memory_section.memory(MemoryType {
        minimum: u64::from(2.max(data_base.div_ceil(65536) + 1)),
        maximum: Some(MAX_MEMORY_PAGES),
        memory64: false,
        shared: false,
        page_size_log2: None,
    });
    export_section.export("memory", ExportKind::Memory, 0);
    let mut global_section = GlobalSection::new();
    global_section.global(
        GlobalType {
            val_type: ValType::I32,
            mutable: true,
            shared: false,
        },
        &ConstExpr::i32_const(STACK_TOP as i32),
    );
    // The stack pointer, for the runtime: below zero, the stack overflowed;
    // after a trap it puts it back.
    export_section.export("oxeon_stack", ExportKind::Global, 0);
    global_section.global(
        GlobalType {
            val_type: ValType::I32,
            mutable: false,
            shared: false,
        },
        &ConstExpr::i32_const(data_base as i32),
    );
    export_section.export("oxeon_data_base", ExportKind::Global, 1);
    // The heap: a bump allocator over the call's arena. The host moves it
    // past its data before each call, which also frees everything.
    global_section.global(
        GlobalType {
            val_type: ValType::I32,
            mutable: true,
            shared: false,
        },
        &ConstExpr::i32_const(data_base as i32),
    );
    export_section.export("oxeon_heap", ExportKind::Global, 2);
    // Fuel: the host sets the budget before each call; until then there's
    // no limit (functions called without a host still run).
    global_section.global(
        GlobalType {
            val_type: ValType::I64,
            mutable: true,
            shared: false,
        },
        &ConstExpr::i64_const(i64::MAX),
    );
    export_section.export("oxeon_fuel", ExportKind::Global, emit::FUEL);
    // The free-list allocator's table of lists, one per size class: made
    // on its first use.
    global_section.global(
        GlobalType {
            val_type: ValType::I32,
            mutable: true,
            shared: false,
        },
        &ConstExpr::i32_const(0),
    );
    module.section(&type_section);
    if n_imports > 0 {
        module.section(&import_section);
    }
    module.section(&func_section);
    // The function table `dyn` method calls go through (needed by any
    // module with an indirect call, even with no method tables).
    if !table.is_empty() || !indirect.is_empty() {
        let mut tables = TableSection::new();
        tables.table(TableType {
            element_type: RefType::FUNCREF,
            minimum: table.len() as u64,
            maximum: Some(table.len() as u64),
            table64: false,
            shared: false,
        });
        module.section(&tables);
    }
    module.section(&memory_section);
    module.section(&global_section);
    module.section(&export_section);
    if !table.is_empty() {
        let functions: Vec<u32> = table.iter().map(|i| i + n_imports).collect();
        let mut elements = ElementSection::new();
        elements.active(
            Some(0),
            &ConstExpr::i32_const(0),
            Elements::Functions(std::borrow::Cow::Owned(functions)),
        );
        module.section(&elements);
    }
    module.section(&code_section);
    if !strings.is_empty() {
        let mut data = wasm_encoder::DataSection::new();
        data.active(
            0,
            &ConstExpr::i32_const(STACK_TOP as i32),
            strings.iter().copied(),
        );
        module.section(&data);
    }
    // `format!`'s messages, for the runtime that fills them in: every
    // message's pieces, in order (their indexes are the sites'). A caught
    // panic's message is filled in too, for its payload.
    if log_sites
        .iter()
        .any(|s| s.level == oxeon_syntax::format::Level::Format)
        || imports.contains(&"panic_message")
    {
        let mut data = Vec::new();
        for site in &log_sites {
            oxeon_syntax::format::encode_pieces(&mut data, &site.pieces);
        }
        module.section(&wasm_encoder::CustomSection {
            name: "oxeon.format".into(),
            data: data.into(),
        });
    }

    let mut notes: Vec<Diagnostic> = candidates
        .iter()
        .filter_map(|c| {
            let reason = skipped.get(&(Callee::Fn(c.def), Vec::new()))?;
            Some(Diagnostic::note(
                format!(
                    "`{}` isn't compiled to WebAssembly yet: it {reason}",
                    c.export_name
                ),
                res.def(c.def).name_span,
            ))
        })
        .collect();
    for ((callee, args), reason) in &skipped {
        let def = match callee {
            Callee::Fn(def) | Callee::Tracked(def, _) => def,
            Callee::System(def) => {
                notes.push(Diagnostic::note(
                    format!(
                        "`{}` isn't compiled to WebAssembly yet: it {reason}",
                        res.def(*def).name
                    ),
                    res.def(*def).name_span,
                ));
                continue;
            }
            // A closure that can't be compiled: its caller's note says so too.
            Callee::Closure(id) | Callee::ClosurePointer(id) => {
                notes.push(Diagnostic::note(
                    format!("a closure isn't compiled to WebAssembly yet: it {reason}"),
                    oxeon_diagnostics::Span::new(*id, *id + 1),
                ));
                continue;
            }
        };
        if args.is_empty() {
            continue;
        }
        let tys: Vec<String> = args.iter().map(|t| t.display(res)).collect();
        notes.push(Diagnostic::note(
            format!(
                "`{}::<{}>` isn't compiled to WebAssembly yet: it {reason}",
                res.def(*def).name,
                tys.join(", ")
            ),
            res.def(*def).name_span,
        ));
    }
    notes.extend(unsupported_signatures(
        &file.items,
        res,
        types,
        &layouts,
        &lcx,
        &candidates,
    ));

    let mut systems = Vec::new();
    for c in &compiled {
        // A function without parameters is a system too when `plugin` adds
        // it to a schedule (`fn tick() { .. }`).
        let no_params = Vec::new();
        let params = match &c.system {
            Some(params) => params,
            None if c.params.is_empty()
                && c.ret == RetRepr::None
                && c.closure.is_none()
                && c.subst.is_empty()
                && own(c)
                && schedules
                    .as_ref()
                    .is_some_and(|map| map.contains_key(&c.export_name)) =>
            {
                &no_params
            }
            None => continue,
        };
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
            after: Vec::new(),
        });
    }
    // A function `plugin` adds to a schedule that can't run as a system: a
    // warning, not just a note, since the mod otherwise silently does less.
    if let Some(map) = &schedules {
        let mut added: Vec<(&String, &String)> = map.iter().collect();
        added.sort();
        for (name, schedule) in added {
            if systems.iter().any(|s| &s.name == name) {
                continue;
            }
            let Some(def) = res
                .defs
                .iter()
                .position(|d| d.kind == DefKind::Function && d.parent.is_none() && &d.name == name)
                .map(|i| DefId(i as u32))
            else {
                continue;
            };
            let prefix = format!("`{name}` isn't compiled to WebAssembly yet: it ");
            let why = match notes.iter().find_map(|n| n.message.strip_prefix(&prefix)) {
                Some(reason) => format!("it isn't compiled to WebAssembly yet (it {reason})"),
                None => "its parameters aren't all system parameters (`Res`, `ResMut`, `Query`, `Commands`, `MessageReader`, `MessageWriter`), or it returns something other than `()` or `Result<(), E>`".to_owned(),
            };
            notes.push(
                Diagnostic::warning(
                    format!("`{name}` is added to `{schedule}` but won't run: {why}"),
                    res.def(def).name_span,
                )
                .with_code("system_wont_run"),
            );
        }
    }
    // How `add_systems` orders them: sorted so (with no cycle) a system
    // comes after those it runs after, and each knows which those are.
    match system_order(&file.items) {
        Some(Ok((order, edges, spans))) => {
            systems.sort_by_key(|s| {
                order
                    .iter()
                    .position(|n| *n == s.name)
                    .unwrap_or(usize::MAX)
            });
            for s in &mut systems {
                for (first, then) in &edges {
                    if *then == s.name && *first != s.name && !s.after.contains(first) {
                        s.after.push(first.clone());
                    }
                }
            }
            notes.extend(ambiguities(&systems, &spans));
        }
        Some(Err((cycle, span))) => {
            notes.push(
                Diagnostic::warning(
                    format!(
                        "the systems' order has a cycle (`{}`): none of the order is kept, so they run in any order",
                        cycle.join("`, `")
                    ),
                    span,
                )
                .with_code("system_order_cycle"),
            );
        }
        None => {}
    }
    notes.sort_by_key(|d| d.span.start);

    let functions = compiled
        .iter()
        .filter(|c| c.exported() && own(c))
        .map(|c| FunctionInfo {
            name: c.export_name.clone(),
            params: c.param_tys.iter().map(|t| t.display(res)).collect(),
            result: matches!(c.ret, RetRepr::Value(_)).then(|| c.ret_ty.display(res)),
        })
        .collect();
    let mut layouts: Vec<Layout> = layouts.into_values().collect();
    layouts.sort_by(|a, b| a.name.cmp(&b.name));
    Output {
        wasm: module.finish(),
        exports: compiled
            .iter()
            .filter(|c| c.exported() && own(c))
            .map(|c| c.export_name.clone())
            .collect(),
        functions,
        systems,
        layouts,
        command_components,
        log_sites,
        notes,
    }
}

/// The host-facing layouts of the file's non-generic structs whose fields
/// are numbers, `bool`, `char`, or structs like that (`Vec3` in
/// `Transform`). Fields are in declaration order, each aligned to its own
/// alignment: the same rule as the `layout` module's, so the host's offsets are the
/// ones compiled code uses.
fn collect_layouts(items: &[ast::Item], res: &Resolution, out: &mut Layouts) {
    let mut structs = Vec::new();
    collect_structs(items, res, &mut structs);
    // A struct may come before the structs its fields use: repeat until
    // nothing more can be laid out.
    loop {
        let before = out.len();
        for (def, name, fields) in &structs {
            if out.contains_key(def) {
                continue;
            }
            if let Some(layout) = host_layout(name, fields, res, out) {
                out.insert(*def, layout);
            }
        }
        if out.len() == before {
            break;
        }
    }
}

/// A struct, its name, and its fields with their types.
type StructFields = (DefId, String, Vec<(String, Ty)>);

/// Each struct in `items` (and its modules) with its fields' types.
fn collect_structs(items: &[ast::Item], res: &Resolution, out: &mut Vec<StructFields>) {
    for item in items {
        match &item.kind {
            ast::ItemKind::Struct(s) if s.generics.params.is_empty() => {
                let Some(def) = def_named(res, &s.name) else {
                    continue;
                };
                let fields = match &s.fields {
                    ast::VariantData::Named(fs) => fs
                        .iter()
                        .filter_map(|f| Some((f.name.as_ref()?.name.clone(), lower_ty(&f.ty, res))))
                        .collect(),
                    ast::VariantData::Tuple(fs) => fs
                        .iter()
                        .enumerate()
                        .map(|(i, f)| (i.to_string(), lower_ty(&f.ty, res)))
                        .collect(),
                    ast::VariantData::Unit => Vec::new(),
                };
                out.push((def, s.name.name.clone(), fields));
            }
            ast::ItemKind::Mod(m) => {
                if let Some(items) = &m.items {
                    collect_structs(items, res, out);
                }
            }
            _ => {}
        }
    }
}

/// A struct's host layout, if each field is a scalar or a struct already in
/// `done`.
fn host_layout(
    name: &str,
    fields: &[(String, Ty)],
    res: &Resolution,
    done: &Layouts,
) -> Option<Layout> {
    let none = Layouts::default();
    let mut layout = Layout {
        name: name.to_owned(),
        size: 0,
        align: 1,
        fields: Vec::new(),
    };
    for (field, ty) in fields {
        let (size, align) = match ty {
            Ty::Adt(d, args) if args.is_empty() => {
                let inner = done.get(d)?;
                (inner.size, inner.align)
            }
            _ => match scalar(ty, res, &none) {
                Ok(Some(s)) => (s.size(), s.size()),
                _ => return None,
            },
        };
        let offset = align_to(layout.size, align);
        layout.fields.push(FieldLayout {
            name: field.clone(),
            ty: ty.display(res),
            offset,
        });
        layout.size = offset + size;
        layout.align = layout.align.max(align);
    }
    layout.size = align_to(layout.size, layout.align);
    Some(layout)
}

/// The most memory a module declares: 64 MiB, the runtime's default limit.
/// Natively the runtime enforces its own limit too; in the browser, where
/// nothing else can, this maximum is the limit (the web backend refuses
/// modules whose maximum is above the configured one).
const MAX_MEMORY_PAGES: u64 = 1024;

/// Where the stack starts (it grows down): 1 MiB, Rust's stack on wasm32.
const STACK_TOP: u32 = 1 << 20;

/// How a parameter arrives.
#[derive(Clone)]
enum ParamRepr {
    /// A value of a zero-sized type (`()`, a function item): nothing.
    None,
    Value(Scalar),
    /// A struct, enum or tuple: an `i32` pointer to a copy the callee owns.
    Memory,
    /// Two `i32`s: rows pointer and row count.
    Query(QueryLocal),
}

/// How a result is returned.
#[derive(Clone, Copy, PartialEq)]
enum RetRepr {
    None,
    Value(Scalar),
    /// Written through a hidden first parameter pointing at the caller's
    /// destination.
    Memory,
}

#[derive(Clone)]
struct QueryLocal {
    /// Each item's struct and whether it's borrowed mutably.
    items: Vec<(bool, DefId)>,
    offsets: Vec<u32>,
    row_size: u32,
}

#[derive(Clone)]
struct Candidate<'a> {
    def: DefId,
    /// Type arguments, for an instance of a generic function.
    type_args: Vec<Ty>,
    subst: HashMap<DefId, Ty>,
    export_name: String,
    /// The function, or `None` for a closure body.
    item: Option<&'a ast::FnItem>,
    /// For a closure body: the closure's id.
    closure: Option<u32>,
    /// Including `self` (and a closure's environment).
    params: Vec<(DefId, ParamRepr)>,
    param_tys: Vec<Ty>,
    ret: RetRepr,
    ret_ty: Ty,
    /// `Some` for Bevy systems.
    system: Option<Vec<SystemParam>>,
    /// A system that returns `Result<(), E>`: its parameters. The system
    /// the host calls is compiled again from it ([`Callee::System`]); this
    /// one, for Oxeon's own calls, isn't exported.
    fallible_system: Option<Vec<SystemParam>>,
    /// The system compiled from a [`fallible_system`](Self::fallible_system):
    /// it returns nothing, and reports an `Err` to the host.
    reports_err: bool,
}

impl Candidate<'_> {
    fn wasm_params(&self) -> Vec<ValType> {
        let sret = (self.ret == RetRepr::Memory).then_some(ValType::I32);
        sret.into_iter()
            .chain(self.params.iter().flat_map(|(_, p)| match p {
                ParamRepr::None => Vec::new(),
                ParamRepr::Value(s) => vec![s.val_type()],
                ParamRepr::Memory => vec![ValType::I32],
                ParamRepr::Query(_) => vec![ValType::I32, ValType::I32],
            }))
            .collect()
    }

    /// Whether the host can call it: systems, and functions with only numbers
    /// in and out.
    fn exported(&self) -> bool {
        // Systems are called by the host however their parameters are
        // passed (`Commands` is a pointer).
        if self.system.is_some() {
            return true;
        }
        // Its system is exported under its name.
        if self.fallible_system.is_some() {
            return false;
        }
        self.type_args.is_empty()
            && self.ret != RetRepr::Memory
            && self
                .params
                .iter()
                .all(|(_, p)| !matches!(p, ParamRepr::Memory))
    }
}

/// Free functions, and methods in `impl` blocks, including in inline
/// modules.
fn collect_fns<'a>(
    items: &'a [ast::Item],
    prefix: &str,
    cx: &FnsCx,
    out: &mut Vec<Candidate<'a>>,
    generic: &mut HashMap<DefId, GenericFn<'a>>,
) {
    for item in items {
        match &item.kind {
            ast::ItemKind::Fn(f) => add_fn(f, prefix.to_owned(), &[], cx, out, generic),
            ast::ItemKind::Impl(i) => {
                // `impl Concat for &str`: named after the type behind the
                // reference, marked so it's apart from `impl .. for str`.
                let (mut self_ty, mut refs) = (&i.self_ty, String::new());
                while let ast::TyKind::Ref { ty, .. } = &self_ty.kind {
                    self_ty = ty;
                    refs.push('&');
                }
                // `impl Pattern for &[char]`: named after the slice.
                if let ast::TyKind::Slice(_) | ast::TyKind::Array { .. } = &self_ty.kind {
                    let impl_generics: Vec<DefId> = i
                        .generics
                        .params
                        .iter()
                        .filter_map(|p| match p {
                            ast::GenericParam::Type { name, .. }
                            | ast::GenericParam::Const { name, .. } => def_named(cx.res, name),
                            _ => None,
                        })
                        .collect();
                    for assoc in &i.items {
                        if let ast::AssocItemKind::Fn(f) = &assoc.kind {
                            add_fn(
                                f,
                                format!("{prefix}{refs}[_]::"),
                                &impl_generics,
                                cx,
                                out,
                                generic,
                            );
                        }
                    }
                    continue;
                }
                let path = match &self_ty.kind {
                    ast::TyKind::Path(path) => path,
                    // `impl dyn Any { .. }`.
                    ast::TyKind::DynTrait(bounds) => match bounds.first() {
                        Some(ast::GenericBound::Trait { path, .. }) => path,
                        _ => continue,
                    },
                    _ => continue,
                };
                let dyn_ = if matches!(self_ty.kind, ast::TyKind::DynTrait(_)) {
                    "dyn "
                } else {
                    ""
                };
                let Some(type_name) = path
                    .segments
                    .last()
                    .map(|s| format!("{refs}{dyn_}{}", s.ident.name))
                else {
                    continue;
                };
                let impl_generics: Vec<DefId> = i
                    .generics
                    .params
                    .iter()
                    .filter_map(|p| match p {
                        ast::GenericParam::Type { name, .. } => def_named(cx.res, name),
                        _ => None,
                    })
                    .collect();
                for assoc in &i.items {
                    if let ast::AssocItemKind::Fn(f) = &assoc.kind {
                        add_fn(
                            f,
                            format!("{prefix}{type_name}::"),
                            &impl_generics,
                            cx,
                            out,
                            generic,
                        );
                    }
                }
            }
            // A trait's default methods are generic over `Self`: one instance
            // per type that uses the default.
            ast::ItemKind::Trait(t) => {
                let Some(trait_def) = def_named(cx.res, &t.name) else {
                    continue;
                };
                for assoc in &t.items {
                    if let ast::AssocItemKind::Fn(f) = &assoc.kind
                        && f.body.is_some()
                    {
                        add_fn(
                            f,
                            format!("{prefix}{}::", t.name.name),
                            &[trait_def],
                            cx,
                            out,
                            generic,
                        );
                    }
                }
            }
            ast::ItemKind::Mod(m) => {
                if let Some(items) = &m.items {
                    collect_fns(
                        items,
                        &format!("{prefix}{}::", m.name.name),
                        cx,
                        out,
                        generic,
                    );
                }
            }
            _ => {}
        }
    }
}

/// A function is generic if it or its impl has type parameters; it's then
/// compiled once per set of type arguments it's called with.
fn add_fn<'a>(
    f: &'a ast::FnItem,
    prefix: String,
    impl_generics: &[DefId],
    cx: &FnsCx,
    out: &mut Vec<Candidate<'a>>,
    generic: &mut HashMap<DefId, GenericFn<'a>>,
) {
    // The library's intrinsics are code generation's own: they have no
    // body to compile.
    if f.body.is_none() {
        return;
    }
    // A prelude function the program doesn't use: it has no types to
    // compile with.
    if f.sig.name.span.start as usize >= cx.own_len
        && !cx.types.all_checked
        && def_named(cx.res, &f.sig.name).is_none_or(|d| !cx.types.checked_fns.contains(&d))
    {
        return;
    }
    let mut params = impl_generics.to_vec();
    params.extend(generic_params(cx.res, f));
    if params.is_empty() {
        let none = HashMap::default();
        if let Ok(c) = candidate(f, &prefix, cx.res, cx.types, cx.layouts, cx.lcx, &none) {
            out.push(c);
        }
    } else if let Some(def) = def_named(cx.res, &f.sig.name) {
        generic.insert(
            def,
            GenericFn {
                prefix,
                item: f,
                params,
            },
        );
    }
}

/// What finding functions needs.
struct FnsCx<'a> {
    res: &'a Resolution,
    types: &'a TypeckResults,
    /// Where the prelude starts: its functions are only candidates if the
    /// program uses them (the type checker checked them).
    own_len: usize,
    layouts: &'a Layouts,
    lcx: &'a LayoutCx<'a>,
}

/// A generic function, compiled per instance.
struct GenericFn<'a> {
    prefix: String,
    item: &'a ast::FnItem,
    /// Its impl's type parameters, then its own (the order of
    /// [`TypeckResults::call_type_args`]).
    params: Vec<DefId>,
}

/// `Res`, `ResMut` or `Query`, when that's how the parameter is written.
fn bevy_param_kind(ty: &ast::Ty) -> Option<&str> {
    let ast::TyKind::Path(path) = &ty.kind else {
        return None;
    };
    let name = path.segments.last()?.ident.name.as_str();
    matches!(
        name,
        "Res" | "ResMut" | "Query" | "Commands" | "MessageReader" | "MessageWriter"
    )
    .then_some(name)
}

/// The filters of `Query<D, F>`, by component name.
#[derive(Default)]
struct Filters {
    with: Vec<String>,
    without: Vec<String>,
    changed: Vec<String>,
    added: Vec<String>,
}

/// The `With`, `Without`, `Changed` and `Added` filters of `Query<D, F>`.
/// `F` is one filter or a tuple of them.
fn query_filters(ty: &ast::Ty) -> Filters {
    let mut out = Filters::default();
    let ast::TyKind::Path(path) = &ty.kind else {
        return out;
    };
    let Some(ast::GenericArgs::AngleBracketed { args, .. }) =
        path.segments.last().and_then(|s| s.args.as_ref())
    else {
        return out;
    };
    let types: Vec<&ast::Ty> = args
        .iter()
        .filter_map(|a| match a {
            ast::GenericArg::Type(t) => Some(t),
            _ => None,
        })
        .collect();
    let Some(filter) = types.get(1) else {
        return out;
    };
    let filters: Vec<&ast::Ty> = match &filter.kind {
        ast::TyKind::Tuple(ts) => ts.iter().collect(),
        _ => vec![filter],
    };
    for f in filters {
        let ast::TyKind::Path(p) = &f.kind else {
            continue;
        };
        let Some(last) = p.segments.last() else {
            continue;
        };
        let Some(ast::GenericArgs::AngleBracketed { args, .. }) = &last.args else {
            continue;
        };
        let Some(ast::GenericArg::Type(t)) = args.first() else {
            continue;
        };
        let ast::TyKind::Path(cp) = &t.kind else {
            continue;
        };
        let Some(component) = cp.segments.last().map(|s| s.ident.name.clone()) else {
            continue;
        };
        match last.ident.name.as_str() {
            "With" => out.with.push(component),
            "Without" => out.without.push(component),
            "Changed" => out.changed.push(component),
            "Added" => out.added.push(component),
            _ => {}
        }
    }
    out
}

fn candidate<'a>(
    f: &'a ast::FnItem,
    prefix: &str,
    res: &Resolution,
    types: &TypeckResults,
    layouts: &Layouts,
    lcx: &LayoutCx,
    subst: &HashMap<DefId, Ty>,
) -> Result<Candidate<'a>> {
    let def = def_named(res, &f.sig.name).ok_or("isn't resolved")?;
    if f.body.is_none() || f.sig.is_async {
        return Err("is async".to_owned());
    }
    let mut params = Vec::new();
    let mut param_tys = Vec::new();
    if let Some(sp) = &f.sig.self_param {
        let self_def = oxeon_mir::build::self_param(res, sp).ok_or("has an unresolved `self`")?;
        let ty = &types.normalize(
            &types
                .binding_types
                .get(&self_def)
                .ok_or("has an untyped `self`")?
                .subst(subst),
        );
        params.push((self_def, param_repr(lcx, ty)?));
        param_tys.push(ty.clone());
    }
    let mut system = Vec::new();
    // Whether every parameter is a system parameter (with none, `plugin`
    // decides).
    let mut system_params = f.sig.self_param.is_none();
    for p in &f.sig.params {
        let PatKind::Ident {
            name, sub: None, ..
        } = &p.pat.kind
        else {
            return Err("takes a parameter pattern".to_owned());
        };
        let pdef = def_named(res, name).ok_or("has an unresolved parameter")?;
        let ty = &types.normalize(
            &types
                .binding_types
                .get(&pdef)
                .ok_or("has an untyped parameter")?
                .subst(subst),
        );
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
                let Ty::Adt(d, _) = item else {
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
            let filters = query_filters(&p.ty);
            if kind == Some("MessageReader") {
                system.push(SystemParam::Messages {
                    ty: components[0].ty.clone(),
                    row_size: q.row_size,
                });
                params.push((pdef, ParamRepr::Query(q)));
                param_tys.push(ty.clone());
                continue;
            }
            system.push(SystemParam::Query {
                row_size: q.row_size,
                components,
                with: filters.with,
                without: filters.without,
                changed: filters.changed,
                added: filters.added,
            });
            params.push((pdef, ParamRepr::Query(q)));
        } else {
            let repr = param_repr(lcx, ty)?;
            match (kind, ty) {
                (Some("Res" | "ResMut"), Ty::Ref(mutable, inner)) => {
                    system.push(SystemParam::Res {
                        ty: inner.display(res),
                        mutable: *mutable,
                    });
                }
                (Some("Commands"), Ty::Adt(..)) => system.push(SystemParam::Commands),
                (Some("MessageWriter"), Ty::Adt(_, args)) => {
                    system.push(SystemParam::MessageWriter {
                        ty: args.first().map_or_else(String::new, |t| t.display(res)),
                    })
                }
                _ => system_params = false,
            }
            params.push((pdef, repr));
        }
        param_tys.push(ty.clone());
    }
    let ret_ty = types.normalize(&oxeon_mir::build::return_type(f, res, types).subst(subst));
    let ret = match lcx.class(&ret_ty)? {
        Class::None => RetRepr::None,
        Class::Scalar(s) => RetRepr::Value(s),
        Class::Memory(_) => RetRepr::Memory,
    };
    let is_system = system_params && !f.sig.params.is_empty() && ret == RetRepr::None;
    // `-> Result<(), E>`: compiled again as a system ([`Callee::System`]).
    let returns_result = matches!(&ret_ty, Ty::Adt(d, args)
        if res.lang(oxeon_types::LangItem::Result) == Some(*d) && args.first() == Some(&Ty::Unit));
    let fallible_system =
        (system_params && returns_result && subst.is_empty()).then(|| system.clone());
    Ok(Candidate {
        def,
        // Set by the caller for instances of generic functions.
        type_args: Vec::new(),
        subst: subst.clone(),
        export_name: format!("{prefix}{}", f.sig.name.name),
        item: Some(f),
        closure: None,
        params,
        param_tys,
        ret,
        ret_ty,
        system: (is_system && subst.is_empty()).then_some(system),
        fallible_system,
        reports_err: false,
    })
}

/// A function's own generic type parameters.
fn generic_params(res: &Resolution, f: &ast::FnItem) -> Vec<DefId> {
    f.sig
        .generics
        .params
        .iter()
        .filter_map(|p| match p {
            ast::GenericParam::Type { name, .. } => def_named(res, name),
            _ => None,
        })
        .collect()
}

fn param_repr(lcx: &LayoutCx, ty: &Ty) -> Result<ParamRepr> {
    match lcx.class(ty)? {
        Class::None => Ok(ParamRepr::None),
        Class::Scalar(s) => Ok(ParamRepr::Value(s)),
        Class::Memory(_) => Ok(ParamRepr::Memory),
    }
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
    let mut v = AddSystems(HashMap::default());
    v.visit_block(plugin);
    Some(v.0)
}

/// How a mod's `plugin` function orders its systems, as Bevy orders them:
/// `(a, b).chain()` runs `a` before `b`, `a.before(b)` and `a.after(b)`
/// likewise. The systems sorted to fit (the order they're added where
/// nothing orders them), and the (first, then) pairs. `Err` with the
/// systems in a cycle, and the `plugin` function's name; `None` without a
/// `plugin`.
#[allow(clippy::type_complexity)]
fn system_order(
    items: &[ast::Item],
) -> Option<
    std::result::Result<
        (
            Vec<String>,
            Vec<(String, String)>,
            HashMap<String, oxeon_diagnostics::Span>,
        ),
        (Vec<String>, oxeon_diagnostics::Span),
    >,
> {
    use oxeon_syntax::visit::{self, Visitor};
    let plugin = items.iter().find_map(|i| match &i.kind {
        ast::ItemKind::Fn(f) if f.sig.name.name == "plugin" => Some(f),
        _ => None,
    })?;
    #[derive(Default)]
    struct Order {
        /// Each system, in the order it's added.
        added: Vec<String>,
        /// (first, then).
        edges: Vec<(String, String)>,
        /// Where each is first added.
        spans: HashMap<String, oxeon_diagnostics::Span>,
    }
    impl Order {
        /// The systems in `e`, recording how its methods order them.
        fn group(&mut self, e: &ast::Expr) -> Vec<String> {
            match &e.kind {
                ExprKind::Path(p) => {
                    let name = p.segments.last().map(|s| s.ident.name.clone());
                    if let Some(name) = &name
                        && !self.added.contains(name)
                    {
                        self.added.push(name.clone());
                        self.spans.insert(name.clone(), e.span);
                    }
                    name.into_iter().collect()
                }
                ExprKind::Paren(e) => self.group(e),
                ExprKind::Tuple(es) => es.iter().flat_map(|e| self.group(e)).collect(),
                ExprKind::MethodCall {
                    receiver,
                    method,
                    args,
                    ..
                } => match method.name.as_str() {
                    "chain" => {
                        let parts: Vec<Vec<String>> = match &receiver.kind {
                            ExprKind::Tuple(es) => es.iter().map(|e| self.group(e)).collect(),
                            _ => vec![self.group(receiver)],
                        };
                        for pair in parts.windows(2) {
                            for a in &pair[0] {
                                for b in &pair[1] {
                                    self.edges.push((a.clone(), b.clone()));
                                }
                            }
                        }
                        parts.concat()
                    }
                    "before" | "after" => {
                        let group = self.group(receiver);
                        let mut others = Vec::new();
                        for a in args {
                            names_in(a, &mut others);
                        }
                        for g in &group {
                            for o in &others {
                                let edge = if method.name == "before" {
                                    (g.clone(), o.clone())
                                } else {
                                    (o.clone(), g.clone())
                                };
                                self.edges.push(edge);
                            }
                        }
                        group
                    }
                    // `run_if`, `in_set`, ...: the systems are the receiver.
                    _ => self.group(receiver),
                },
                _ => Vec::new(),
            }
        }
    }
    fn names_in(e: &ast::Expr, out: &mut Vec<String>) {
        match &e.kind {
            ExprKind::Path(p) => out.extend(p.segments.last().map(|s| s.ident.name.clone())),
            ExprKind::Tuple(es) => es.iter().for_each(|e| names_in(e, out)),
            ExprKind::Paren(e) => names_in(e, out),
            _ => {}
        }
    }
    impl Visitor for Order {
        fn visit_expr(&mut self, e: &ast::Expr) {
            if let ExprKind::MethodCall { method, args, .. } = &e.kind
                && method.name == "add_systems"
                && let [_, systems] = args.as_slice()
            {
                self.group(systems);
            }
            visit::walk_expr(self, e);
        }
    }
    let mut order = Order::default();
    order.visit_block(plugin.body.as_ref()?);
    // Kahn's algorithm, taking the earliest added of those ready.
    let mut left = order.added.clone();
    let mut sorted = Vec::new();
    while !left.is_empty() {
        let ready = left.iter().position(|s| {
            !order
                .edges
                .iter()
                .any(|(a, b)| b == s && a != s && left.contains(a))
        });
        match ready {
            Some(i) => sorted.push(left.remove(i)),
            None => return Some(Err((left, plugin.sig.name.span))),
        }
    }
    Some(Ok((sorted, order.edges, order.spans)))
}

/// What a system parameter uses, to find systems that conflict as Bevy
/// does: the data, whether it's changed, and the query's filters.
struct Use<'a> {
    data: String,
    writes: bool,
    with: Vec<&'a str>,
    without: Vec<&'a str>,
}

fn uses(s: &SystemInfo) -> Vec<Use<'_>> {
    let mut out = Vec::new();
    for p in &s.params {
        match p {
            SystemParam::Query {
                components,
                with,
                without,
                changed,
                added,
                ..
            } => {
                let has: Vec<&str> = components
                    .iter()
                    .filter(|c| c.ty != "Entity")
                    .map(|c| c.ty.as_str())
                    .chain(with.iter().chain(changed).chain(added).map(String::as_str))
                    .collect();
                for c in components.iter().filter(|c| c.ty != "Entity") {
                    out.push(Use {
                        data: format!("`{}`", c.ty),
                        writes: c.mutable,
                        with: has.clone(),
                        without: without.iter().map(String::as_str).collect(),
                    });
                }
            }
            SystemParam::Res { ty, mutable } => out.push(Use {
                data: format!("the resource `{ty}`"),
                writes: *mutable,
                with: Vec::new(),
                without: Vec::new(),
            }),
            SystemParam::Messages { ty, .. } => out.push(Use {
                data: format!("`{ty}` messages"),
                writes: false,
                with: Vec::new(),
                without: Vec::new(),
            }),
            SystemParam::MessageWriter { ty } => out.push(Use {
                data: format!("`{ty}` messages"),
                writes: true,
                with: Vec::new(),
                without: Vec::new(),
            }),
            SystemParam::Commands => {}
        }
    }
    out
}

/// Warnings for two systems in the same schedule that use the same data,
/// one of them changing it, with no order between them: Bevy may run them
/// in either order (Bevy's "system order ambiguity").
fn ambiguities(
    systems: &[SystemInfo],
    spans: &HashMap<String, oxeon_diagnostics::Span>,
) -> Vec<Diagnostic> {
    // Whether `a` runs after `b`, through any chain of `after`.
    let after = |a: &str, b: &str| -> bool {
        let mut todo = vec![a];
        let mut seen = std::collections::HashSet::new();
        while let Some(n) = todo.pop() {
            let Some(s) = systems.iter().find(|s| s.name == n) else {
                continue;
            };
            for first in &s.after {
                if first == b {
                    return true;
                }
                if seen.insert(first.as_str()) {
                    todo.push(first);
                }
            }
        }
        false
    };
    let mut out = Vec::new();
    for (i, a) in systems.iter().enumerate() {
        for b in &systems[i + 1..] {
            // `Startup` systems run one at a time, in order, when the mod
            // loads.
            let (Some(sa), Some(sb)) = (&a.schedule, &b.schedule) else {
                continue;
            };
            if sa != sb || sa == "Startup" || after(&a.name, &b.name) || after(&b.name, &a.name) {
                continue;
            }
            let (ua, ub) = (uses(a), uses(b));
            let mut shared: Vec<(String, Option<&str>)> = Vec::new();
            for x in &ua {
                for y in &ub {
                    let disjoint = x.with.iter().any(|w| y.without.contains(w))
                        || y.with.iter().any(|w| x.without.contains(w));
                    if x.data != y.data || !(x.writes || y.writes) || disjoint {
                        continue;
                    }
                    let changer = match (x.writes, y.writes) {
                        (true, true) => None,
                        (true, false) => Some(a.name.as_str()),
                        _ => Some(b.name.as_str()),
                    };
                    if !shared.iter().any(|(d, _)| *d == x.data) {
                        shared.push((x.data.clone(), changer));
                    }
                }
            }
            if shared.is_empty() {
                continue;
            }
            let (Some(&span_a), Some(&span_b)) = (spans.get(&a.name), spans.get(&b.name)) else {
                continue;
            };
            let (first, second, span, other) = if span_a.start <= span_b.start {
                (&a.name, &b.name, span_b, span_a)
            } else {
                (&b.name, &a.name, span_a, span_b)
            };
            let what: Vec<String> = shared
                .iter()
                .map(|(data, changer)| match changer {
                    Some(c) => format!("{data} (`{c}` changes it)"),
                    None => format!("{data} (both change it)"),
                })
                .collect();
            out.push(
                Diagnostic::warning(
                    format!(
                        "`{first}` and `{second}` may run in either order: both use {}",
                        what.join(", ")
                    ),
                    span,
                )
                .with_label(other, format!("`{first}` is added here"))
                .with_note("as in Bevy, systems with no order between them may run in either order, or at the same time")
                .with_help(format!(
                    "order them: `({first}, {second}).chain()`, `{first}.before({second})` or `{second}.before({first})`"
                ))
                .with_code("system_order_ambiguity"),
            );
        }
    }
    out
}

/// Notes for functions skipped before compiling (methods, generics, ...).
fn unsupported_signatures(
    items: &[ast::Item],
    res: &Resolution,
    types: &TypeckResults,
    layouts: &Layouts,
    lcx: &LayoutCx,
    candidates: &[Candidate],
) -> Vec<Diagnostic> {
    let mut notes = Vec::new();
    for item in items {
        match &item.kind {
            ast::ItemKind::Fn(f) if f.body.is_some() => {
                let Some(def) = def_named(res, &f.sig.name) else {
                    continue;
                };
                if candidates.iter().any(|c| c.def == def) || !f.sig.generics.params.is_empty() {
                    continue;
                }
                if let Err(reason) = candidate(f, "", res, types, layouts, lcx, &HashMap::default())
                {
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
                        items, res, types, layouts, lcx, candidates,
                    ));
                }
            }
            _ => {}
        }
    }
    notes
}

type Result<T> = std::result::Result<T, String>;

/// A function instance: a function and its type arguments (none for
/// ordinary functions).
type Key = (Callee, Vec<Ty>);

/// What a function instance is the body of.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Callee {
    Fn(DefId),
    /// A closure, by id.
    Closure(u32),
    /// A closure that captures nothing, called through a `fn` pointer:
    /// its body without the (empty) environment parameter.
    ClosurePointer(u32),
    /// A function returning `Result<(), E>`, compiled as the system the
    /// host calls: it returns nothing, and reports an `Err`.
    System(DefId),
    /// A `#[track_caller]` function, for the call at this place in the
    /// program: its panics say they're there.
    Tracked(DefId, oxeon_diagnostics::Span),
}

/// The functions in the module, in function-index order. Generic functions
/// get an instance per set of type arguments, added when a call first
/// needs it.
struct Instances<'r> {
    res: &'r Resolution,
    /// Where the program's own code ends.
    own_len: usize,
    keys: Vec<Key>,
    index: HashMap<Key, u32>,
    /// Functions compiled per set of type arguments.
    /// The prelude's ordinary functions, compiled when something calls them.
    on_demand: HashSet<DefId>,
    generic: HashSet<DefId>,
    /// Instances that failed, with why.
    skipped: HashMap<Key, String>,
    /// The host functions used, in import order.
    imports: Vec<&'static str>,
    /// Component types used in commands, by the index `oxeon.insert` gets.
    components: Vec<String>,
    /// The logging calls, by the index `oxeon.log` gets.
    log_sites: Vec<oxeon_syntax::format::Site>,
    /// The text of string literals, placed after the stack.
    strings: Vec<u8>,
    string_addrs: HashMap<Vec<u8>, u32>,
    /// Structs the host can build: those with a host [`Layout`].
    host_layouts: HashSet<DefId>,
    types: &'r TypeckResults,
    /// Each trait's methods, in order (a method table's slots).
    traits: &'r HashMap<DefId, Vec<DefId>>,
    /// Method tables for `&dyn Trait`, by trait and type: where their slots
    /// start in `table`.
    vtables: HashMap<(DefId, Ty), u32>,
    /// The function table `call_indirect` goes through: provisional
    /// function indices, like calls.
    table: Vec<u32>,
    /// Signatures of indirect calls, by provisional type index.
    indirect_types: Vec<(Vec<ValType>, Vec<ValType>)>,
    /// Memory from the free-list allocator ([`CodegenOptions::free_list`]).
    free_list: bool,
}

impl Instances<'_> {
    fn add(&mut self, key: Key) -> u32 {
        let i = self.keys.len() as u32;
        self.index.insert(key.clone(), i);
        self.keys.push(key);
        i
    }

    /// The provisional function index for a host import (see
    /// [`emit::IMPORT_BASE`]).
    fn import(&mut self, name: &'static str) -> u32 {
        let i = match self.imports.iter().position(|n| *n == name) {
            Some(i) => i,
            None => {
                self.imports.push(name);
                self.imports.len() - 1
            }
        };
        emit::IMPORT_BASE + i as u32
    }

    /// Where the text of a string literal is in the module's memory (each
    /// distinct text once, after the stack).
    fn intern_str(&mut self, text: &str) -> u32 {
        self.intern_bytes(text.as_bytes())
    }

    /// Where a byte-string literal's bytes are (as `intern_str`).
    fn intern_bytes(&mut self, bytes: &[u8]) -> u32 {
        if let Some(&addr) = self.string_addrs.get(bytes) {
            return addr;
        }
        let addr = STACK_TOP + self.strings.len() as u32;
        self.strings.extend_from_slice(bytes);
        self.string_addrs.insert(bytes.to_vec(), addr);
        addr
    }

    /// The index of a logging call, for `oxeon.log`.
    fn log_site(&mut self, site: &oxeon_syntax::format::Site) -> u32 {
        self.log_sites.push(site.clone());
        self.log_sites.len() as u32 - 1
    }

    /// The index of a component type used in a command.
    fn component(&mut self, ty: &Ty) -> Result<u32> {
        let Ty::Adt(d, _) = ty else {
            return Err(format!(
                "spawns `{}`, which isn't a component",
                ty.display(self.res)
            ));
        };
        if !self.host_layouts.contains(d) {
            return Err(format!(
                "spawns `{}`, which the game can't build (only components with number, `bool` or `char` fields)",
                self.res.def(*d).name
            ));
        }
        let name = self.res.def(*d).name.clone();
        Ok(match self.components.iter().position(|n| *n == name) {
            Some(i) => i as u32,
            None => {
                self.components.push(name);
                self.components.len() as u32 - 1
            }
        })
    }

    /// Where the method table of `ty` as a `dyn trait_def` starts in the
    /// function table, building it the first time.
    fn vtable(&mut self, trait_def: DefId, ty: &Ty) -> Result<u32> {
        if let Some(&base) = self.vtables.get(&(trait_def, ty.clone())) {
            return Ok(base);
        }
        let trait_name = self.res.def(trait_def).name.clone();
        // A closure as a `dyn Fn`: one slot, its body (which takes the
        // closure by address, as the data pointer).
        if matches!(trait_name.as_str(), "Fn" | "FnMut" | "FnOnce") {
            let Ty::Closure(id, generics) = ty else {
                return Err(format!(
                    "uses `{}` as a `dyn {trait_name}` (only closures are, yet)",
                    ty.display(self.res)
                ));
            };
            let slot = self.closure(*id, generics)?;
            let drop = self.dyn_drop(ty)?;
            let base = self.table.len() as u32;
            self.table.push(drop);
            self.table.push(slot);
            self.vtables.insert((trait_def, ty.clone()), base);
            return Ok(base);
        }
        let methods = self.traits.get(&trait_def).cloned().unwrap_or_default();
        // Slot 0: what drops a boxed one (`DYN_DROP`); the methods follow.
        let mut slots = vec![self.dyn_drop(ty)?];
        for m in methods {
            // Object safety: called through a pointer, a method must take
            // `self` by reference. Look at the method that runs (the type's,
            // or the trait's default): a declaration has no typed `self`.
            let (runs, _) = self.resolve_trait_method(m, std::slice::from_ref(ty));
            // Its `self` parameter: the one inside its signature.
            let decl = self.res.def(runs).decl;
            let self_param = self
                .res
                .defs
                .iter()
                .position(|d| {
                    d.kind == DefKind::Param
                        && d.name == "self"
                        && decl.start <= d.name_span.start
                        && d.name_span.end <= decl.end
                })
                .and_then(|p| self.types.binding_types.get(&DefId(p as u32)));
            if !matches!(self_param, Some(Ty::Ref(..))) {
                return Err(format!(
                    "uses `dyn {trait_name}`, but its method `{}` doesn't take `&self` or `&mut self`",
                    self.res.def(m).name
                ));
            }
            slots.push(self.callee(m, std::slice::from_ref(ty), None)?);
        }
        let base = self.table.len() as u32;
        self.table.extend(slots);
        self.vtables.insert((trait_def, ty.clone()), base);
        Ok(base)
    }

    /// The function that drops a `ty` behind a `Box<dyn Trait>` and frees
    /// its block (slot 0 of its method tables).
    fn dyn_drop(&mut self, ty: &Ty) -> Result<u32> {
        let f = self
            .res
            .lang(oxeon_types::LangItem::DynBoxDrop)
            .ok_or("needs `__dyn_box_drop`, which is missing")?;
        self.callee(f, std::slice::from_ref(ty), None)
    }

    /// The function table slot of a function (`Ty::FnDef`) or a closure
    /// that captures nothing (`Ty::Closure`), as a `fn` pointer.
    fn fn_pointer(&mut self, f: &Ty) -> Result<u32> {
        let index = match f {
            Ty::FnDef(def, args) => {
                let d = self.res.def(*def);
                if matches!(d.kind, DefKind::Struct | DefKind::Variant) {
                    return Err(format!(
                        "uses the tuple constructor `{}` as a `fn` pointer",
                        d.name
                    ));
                }
                self.callee(*def, args, None)?
            }
            Ty::Closure(id, generics) => {
                let key = (Callee::ClosurePointer(*id), generics.clone());
                if self.skipped.contains_key(&key) {
                    return Err("uses a closure that isn't compiled yet".to_owned());
                }
                match self.index.get(&key) {
                    Some(&i) => i,
                    None => self.add(key),
                }
            }
            other => {
                return Err(format!(
                    "uses `{}` as a `fn` pointer",
                    other.display(self.res)
                ));
            }
        };
        Ok(self.table_slot(index))
    }

    /// The function table's slot for the function with this index.
    fn table_slot(&mut self, index: u32) -> u32 {
        match self.table.iter().position(|&f| f == index) {
            Some(slot) => slot as u32,
            None => {
                self.table.push(index);
                self.table.len() as u32 - 1
            }
        }
    }

    /// A provisional type index for an indirect call's signature.
    fn indirect_type(&mut self, params: Vec<ValType>, results: Vec<ValType>) -> u32 {
        let sig = (params, results);
        let i = match self.indirect_types.iter().position(|t| *t == sig) {
            Some(i) => i,
            None => {
                self.indirect_types.push(sig);
                self.indirect_types.len() - 1
            }
        };
        i as u32
    }

    /// The function index of a closure's body, for these generic arguments
    /// of the function it's in.
    fn closure(&mut self, id: u32, generics: &[Ty]) -> Result<u32> {
        let key = (Callee::Closure(id), generics.to_vec());
        if self.skipped.contains_key(&key) {
            return Err("calls a closure that isn't compiled yet".to_owned());
        }
        Ok(match self.index.get(&key) {
            Some(&i) => i,
            None => self.add(key),
        })
    }

    /// A call of a trait method for a concrete type (`Self`, the first type
    /// argument): that type's `impl` method, or else the trait's default
    /// method for that type.
    fn resolve_trait_method(&self, def: DefId, args: &[Ty]) -> (DefId, Vec<Ty>) {
        let d = self.res.def(def);
        let in_trait = d
            .parent
            .is_some_and(|p| self.res.def(p).kind == DefKind::Trait);
        // The impl whose type and trait arguments match the call's: `Self`,
        // then the trait's parameters (`Sum<&i32>` and `Sum<i32>` for `i32`
        // are two impls).
        if in_trait && let (Some(tr), Some(self_ty)) = (d.parent, args.first()) {
            let n = self.types.trait_generics.get(&tr).copied().unwrap_or(0);
            let trait_args = args.get(1..1 + n).unwrap_or(&[]);
            // A blanket impl (`impl<T: Display> Shout for T`) matches any
            // type: a type's own impl comes first.
            let blanket = |i: &&oxeon_types::check::TraitImpl| matches!(i.self_ty, Ty::Param(_));
            let impls = self.types.trait_impls.iter().filter(|i| i.trait_ == tr);
            for imp in impls
                .clone()
                .filter(|i| !blanket(i))
                .chain(impls.filter(blanket))
            {
                let mut map = HashMap::default();
                let matches = oxeon_types::check::match_ty(&imp.self_ty, self_ty, &mut map)
                    && imp.trait_args.len() == trait_args.len()
                    && imp
                        .trait_args
                        .iter()
                        .zip(trait_args)
                        .all(|(p, a)| oxeon_types::check::match_ty(p, a, &mut map));
                if !matches {
                    continue;
                }
                if let Some((_, m)) = imp.methods.iter().find(|(name, _)| *name == d.name) {
                    let mut impl_args: Vec<Ty> = imp
                        .generics
                        .iter()
                        .map(|g| map.get(g).cloned().unwrap_or(Ty::Unknown))
                        .collect();
                    impl_args.extend(args.iter().skip(1 + n).cloned());
                    return (*m, impl_args);
                }
                // The impl doesn't override it: the trait's default.
                break;
            }
        }
        let (self_def, self_args) = match args.first().filter(|_| in_trait) {
            Some(Ty::Adt(d, a)) => (*d, a.clone()),
            // `impl Trait for u32`: methods on the primitive's definition.
            Some(t @ (Ty::Int(_) | Ty::Float(_) | Ty::Bool | Ty::Char)) => {
                let name = t.display(self.res);
                match self
                    .res
                    .defs
                    .iter()
                    .position(|p| p.kind == DefKind::Primitive && p.name == name)
                {
                    Some(p) => (DefId(p as u32), Vec::new()),
                    None => return (def, args.to_vec()),
                }
            }
            _ => return (def, args.to_vec()),
        };
        let (self_def, self_args) = (&self_def, &self_args);
        let method = self.res.defs.iter().position(|m| {
            m.kind == DefKind::Method && m.parent == Some(*self_def) && m.name == d.name
        });
        match method {
            Some(m) => {
                let m = DefId(m as u32);
                // A generic impl (`impl<T> Shape for Wrapper<T>`) takes the
                // type's arguments, then the method's own.
                let mut impl_args = if self.generic.contains(&m) {
                    self_args.clone()
                } else {
                    Vec::new()
                };
                // Skip `Self` and the trait's own parameters (`A` in
                // `Sum<A>`): the impl method takes the impl's, then its own.
                let trait_params = d
                    .parent
                    .and_then(|p| self.types.trait_generics.get(&p))
                    .copied()
                    .unwrap_or(0);
                impl_args.extend(args.iter().skip(1 + trait_params).cloned());
                (m, impl_args)
            }
            None => (def, args.to_vec()),
        }
    }

    /// The function index to call for `def` with `args`, called at `at`
    /// (the call site that a `#[track_caller]` function reports, if any).
    fn callee(
        &mut self,
        def: DefId,
        args: &[Ty],
        at: Option<oxeon_diagnostics::Span>,
    ) -> Result<u32> {
        let (def, args) = self.resolve_trait_method(def, args);
        let args = &args[..];
        let key = match at {
            Some(at) if self.res.track_caller.contains(&def) => {
                (Callee::Tracked(def, at), args.to_vec())
            }
            _ => (Callee::Fn(def), args.to_vec()),
        };
        let not_compiled = || {
            format!(
                "calls `{}`, which isn't compiled yet",
                self.res.def(def).name
            )
        };
        if self.skipped.contains_key(&key) {
            return Err(not_compiled());
        }
        if let Some(&i) = self.index.get(&key) {
            return Ok(i);
        }
        if !args.is_empty() && self.generic.contains(&def)
            || args.is_empty()
                && (self.on_demand.contains(&def) || matches!(key.0, Callee::Tracked(..)))
        {
            return Ok(self.add(key));
        }
        Err(not_compiled())
    }
}

/// Lowers a candidate to MIR and compiles that. `caller`: for a
/// `#[track_caller]` instance, the call site its panics report.
fn compile_fn(
    c: &Candidate,
    cx: &oxeon_mir::Context,
    lcx: &LayoutCx,
    calls: &RefCell<Instances>,
    caller: Option<oxeon_diagnostics::Span>,
) -> Result<emit::Emitted> {
    oxeon_mir::build::for_caller(caller, || compile_fn_body(c, cx, lcx, calls, caller))
}

fn compile_fn_body(
    c: &Candidate,
    cx: &oxeon_mir::Context,
    lcx: &LayoutCx,
    calls: &RefCell<Instances>,
    caller: Option<oxeon_diagnostics::Span>,
) -> Result<emit::Emitted> {
    let reprs: Vec<ParamRepr> = c.params.iter().map(|(_, r)| r.clone()).collect();
    if let Some(id) = c.closure {
        let mut mir = oxeon_mir::build_closure(cx, id, &c.subst)?;
        oxeon_mir::passes::lower(cx, &mut mir)?;
        return emit::function(&mir, &reprs, c.ret, lcx, calls, caller);
    }
    let item = c.item.expect("functions have items");
    let body = item.body.as_ref().expect("candidates have bodies");
    let params: Vec<(DefId, Ty)> = c
        .params
        .iter()
        .zip(&c.param_tys)
        .map(|((def, _), ty)| (*def, ty.clone()))
        .collect();
    let mut mir = if c.reports_err {
        // A program's `main` reports its error as Rust does: `Error: {e:?}`.
        let debug = c.system.is_none();
        oxeon_mir::build_fallible_system(cx, body, &params, c.ret_ty.clone(), &c.subst, debug)?
    } else {
        oxeon_mir::build(cx, body, &params, c.ret_ty.clone(), &c.subst)?
    };
    oxeon_mir::passes::lower(cx, &mut mir)?;
    emit::function(&mir, &reprs, c.ret, lcx, calls, caller)
}

/// A closure body, compiled as a function: its environment (the closure
/// value) by pointer, then its parameters.
fn closure_candidate<'a>(
    id: u32,
    generics: &[Ty],
    types: &TypeckResults,
    lcx: &LayoutCx,
) -> Result<Candidate<'a>> {
    let info = types.closures.get(&id).ok_or("has an untyped closure")?;
    // The generic parameters of the function it's in, for this instance.
    let subst: HashMap<DefId, Ty> = info
        .generics
        .iter()
        .copied()
        .zip(generics.iter().cloned())
        .collect();
    // Closures aren't functions with definitions; this one is never used.
    let none = DefId(u32::MAX);
    let mut params = vec![(none, ParamRepr::Memory)];
    let mut param_tys = vec![Ty::Closure(id, generics.to_vec())];
    for t in &info.params {
        let t = types.normalize(&t.subst(&subst));
        params.push((none, param_repr(lcx, &t)?));
        param_tys.push(t);
    }
    let ret_ty = types.normalize(&info.ret.subst(&subst));
    let ret = match lcx.class(&ret_ty)? {
        Class::None => RetRepr::None,
        Class::Scalar(s) => RetRepr::Value(s),
        Class::Memory(_) => RetRepr::Memory,
    };
    Ok(Candidate {
        def: none,
        type_args: Vec::new(),
        subst,
        export_name: if generics.is_empty() {
            format!("{{closure@{id}}}")
        } else {
            let tys: Vec<String> = generics.iter().map(|t| t.display(lcx.res)).collect();
            format!("{{closure@{id}}}::<{}>", tys.join(", "))
        },
        item: None,
        closure: Some(id),
        params,
        param_tys,
        ret,
        ret_ty,
        system: None,
        fallible_system: None,
        reports_err: false,
    })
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

/// The module WASI Preview 1's functions are imported from.
fn oxeon_runtime_wasi_module() -> &'static str {
    "wasi_snapshot_preview1"
}

/// The name a WASI function is imported under in the list of imports
/// (`wasi:fd_write`), interned once.
pub(crate) fn wasi_import_name(name: &str) -> &'static str {
    use std::sync::{Mutex, OnceLock};
    static NAMES: OnceLock<Mutex<Vec<&'static str>>> = OnceLock::new();
    let full = format!("wasi:{name}");
    let mut names = NAMES
        .get_or_init(|| Mutex::new(Vec::new()))
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if let Some(n) = names.iter().find(|n| **n == full) {
        return n;
    }
    let leaked: &'static str = Box::leak(full.into_boxed_str());
    names.push(leaked);
    leaked
}

/// The signature of a WASI Preview 1 function the library uses, as its
/// specification gives it.
pub(crate) fn wasi_signature(name: &str) -> Option<(Vec<ValType>, Vec<ValType>)> {
    use ValType::{I32, I64};
    Some(match name {
        "args_get" | "args_sizes_get" | "environ_get" | "environ_sizes_get" | "fd_prestat_get"
        | "fd_filestat_get" => (vec![I32, I32], vec![I32]),
        "clock_time_get" => (vec![I32, I64, I32], vec![I32]),
        "fd_write" | "fd_read" => (vec![I32, I32, I32, I32], vec![I32]),
        "fd_close" | "fd_sync" => (vec![I32], vec![I32]),
        "fd_seek" => (vec![I32, I64, I32, I32], vec![I32]),
        "fd_prestat_dir_name"
        | "path_create_directory"
        | "path_unlink_file"
        | "path_remove_directory" => (vec![I32, I32, I32], vec![I32]),
        "fd_readdir" => (vec![I32, I32, I32, I64, I32], vec![I32]),
        "path_open" => (vec![I32, I32, I32, I32, I32, I64, I64, I32, I32], vec![I32]),
        "path_filestat_get" => (vec![I32, I32, I32, I32, I32], vec![I32]),
        "path_rename" => (vec![I32, I32, I32, I32, I32, I32], vec![I32]),
        "proc_exit" => (vec![I32], vec![]),
        _ => return None,
    })
}
