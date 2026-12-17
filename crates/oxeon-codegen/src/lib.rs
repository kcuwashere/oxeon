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

mod candidates;
mod emit;
mod frame;
mod instances;
mod layout;
mod names;
mod schedule;
mod threads;
use candidates::*;
use instances::*;
pub use names::{OWN_PREFIX, is_shared as is_shared_type, shared_attr, shown as shown_type_names};
pub use schedule::plan_errors;
use schedule::*;

use layout::{Class, LayoutCx};
use oxeon_diagnostics::Diagnostic;
use oxeon_mir::build::def_named;
use oxeon_syntax::ast::{self, ExprKind};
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
    /// The game's methods the module calls, by the index
    /// `oxeon.call_method` gets.
    pub methods: Vec<MethodUse>,
    /// The functions systems observe entities with
    /// (`commands.entity(e).observe(..)`), by export name, by the index
    /// `oxeon.observe` gets.
    pub observed: Vec<String>,
    /// What each `oxeon.log` call fills in, by the site index it passes.
    pub log_sites: Vec<oxeon_syntax::format::Site>,
    /// Notes about functions that couldn't be compiled yet.
    pub notes: Vec<Diagnostic>,
    /// Whether it starts threads (`std::thread::spawn`).
    pub spawns: bool,
    /// Whether it was made for threads ([`CodegenOptions::threads`]): its
    /// memory is imported, shared.
    pub threads: bool,
    /// Each compiled function's line table, by its index in the module:
    /// where its statements' code starts (from the start of its body, as
    /// Wasmtime counts a frame's offset) and their spans, for backtraces.
    pub lines: Vec<(u32, Vec<(u32, oxeon_diagnostics::Span)>)>,
}

/// An exported function, described with Oxeon types (`u32`, `bool`, ...).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FunctionInfo {
    pub name: String,
    pub params: Vec<String>,
    /// `None` for functions that return `()`.
    pub result: Option<String>,
}

/// How a struct or enum is laid out in memory: a struct's fields in
/// declaration order, each aligned to its own alignment; an enum's tag (a
/// `u32` at offset 0, the variant's index) followed by the variant's
/// fields, laid out the same way from there. Shared with the host, which
/// copies components in and out using it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Layout {
    /// The type as Oxeon writes it: `Transform`, `Option<Vec2>`.
    pub name: String,
    pub size: u32,
    pub align: u32,
    /// A struct's fields (an enum has none).
    pub fields: Vec<FieldLayout>,
    /// An enum's variants, by tag: a struct has none.
    pub variants: Vec<VariantLayout>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldLayout {
    /// The field's name, or its index (`"0"`) in a tuple struct.
    pub name: String,
    /// `f32`, `u8`, `bool`, ..., or the name of a struct or enum with its
    /// own [`Layout`] (`Vec3` in `Transform`, `Option<Vec2>`).
    pub ty: String,
    /// From the start of the struct or enum (past the tag, in an enum).
    pub offset: u32,
}

/// An enum's variant: its name and its fields (named, or `"0"`, `"1"`, ...
/// in a tuple variant; none in a unit variant).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VariantLayout {
    pub name: String,
    pub fields: Vec<FieldLayout>,
}

/// A method of the game's the module calls (M10's host table), through
/// `HostTable.call`: the game checks its arguments and result against
/// the method's before the module runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MethodUse {
    /// `ButtonInput<KeyCode>::pressed`.
    pub name: String,
    /// The struct of its arguments, one field each, in order (its layout
    /// is in `layouts`); `None` for a method without arguments.
    pub args: Option<String>,
    /// What it returns: `()`, or a number, `bool` or `char` (`"f32"`).
    pub ret: String,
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
    /// `On<E>`, an observer's event: a pointer to the event, an `E` (its
    /// only field). An observer is added with `app.add_observer`, which
    /// [`SystemInfo::schedule`] gives as [`OBSERVER`].
    On {
        ty: String,
        /// `E` is one of Bevy's lifecycle events (`Add<T>`, ..), as the
        /// library declares them: `ty` names its components.
        lifecycle: bool,
    },
    /// What a closure observing an entity captures, first: a pointer to
    /// the host's copy of the closure value (`size` bytes, aligned to 8),
    /// which the closure may change and the host keeps for its next call.
    Captures {
        size: u32,
        /// Where the closure value holds memory of its own (a `String`,
        /// `Vec` or `Box`), which the host copies with it: empty for
        /// plain data.
        heap: HeapShape,
        /// The export that drops a closure value at the address it's
        /// given (`{closure@id} drop`), when its captures do anything on
        /// drop besides freeing memory (an `impl Drop`): the host calls it
        /// when the observer goes.
        drop: Option<String>,
    },
    /// `Local<T>`: a pointer to the host's copy of the system's own `T`
    /// (`size` bytes, placed at an 8-aligned address), which the call may
    /// change and the host keeps for the system's next call, as it keeps
    /// a closure observer's captures. Before the system's first call the
    /// host calls `default` (an export writing `T::default()` at the
    /// address it's given) for the first value.
    Local {
        size: u32,
        /// Where a `T` holds memory of its own (a `String`, `Vec` or
        /// `Box`): empty for plain data.
        heap: HeapShape,
        default: String,
        /// The export that drops a `T` at the address it's given
        /// (`{local T} drop`), when `T` does anything on drop besides
        /// freeing memory (an `impl Drop`): the host calls it when the
        /// system goes (its mod unloaded or reloaded).
        drop: Option<String>,
    },
}

/// Where a value holds pointers to memory of its own, for the host to
/// copy it whole between calls: [`HeapShape::nodes`], the first one the
/// value's own. Each node describes a value at some address; pointers
/// are 32-bit, in the module's memory.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HeapShape {
    pub nodes: Vec<HeapNode>,
}

impl HeapShape {
    /// Whether the value is plain data (no pointers to follow).
    pub fn is_plain(&self) -> bool {
        self.nodes.is_empty()
    }

    /// Whether a value of it may hold an `Arc` or a `Weak` (one of its
    /// nodes is one).
    pub fn holds_arc(&self) -> bool {
        self.nodes.iter().any(|n| matches!(n, HeapNode::Arc { .. }))
    }

    /// The most values a node may unfold to within one value (its fields,
    /// their fields, each element of an array; a `Vec` or `Box` counts
    /// one): what the host walks before it reads more memory.
    pub const MAX_UNFOLDED: u64 = 1 << 22;

    /// Checks a shape that came from outside the compiler (a module's
    /// metadata), as the host follows it: every node it names is one of
    /// its own; no node holds itself but through a `Vec` or `Box` (whose
    /// memory a value of it then takes); an array's elements take room
    /// (`stride` > 0) and fit in 4 GiB; alignments are powers of two up
    /// to 8; and no node unfolds to more than [`Self::MAX_UNFOLDED`]
    /// values.
    pub fn check(&self) -> std::result::Result<(), String> {
        let n = self.nodes.len();
        let index = |i: u32| {
            ((i as usize) < n)
                .then_some(i as usize)
                .ok_or_else(|| format!("names node {i} of {n}"))
        };
        // Each node's children within a value of it.
        let mut inside: Vec<Vec<usize>> = vec![Vec::new(); n];
        for (i, node) in self.nodes.iter().enumerate() {
            match node {
                HeapNode::Fields(fs) => {
                    for &(_, c) in fs {
                        inside[i].push(index(c)?);
                    }
                }
                HeapNode::Enum(vs) => {
                    for &(_, c) in vs.iter().flatten() {
                        inside[i].push(index(c)?);
                    }
                }
                HeapNode::Array { stride, len, elem } => {
                    if *stride == 0 || stride.checked_mul(*len).is_none() {
                        return Err(format!(
                            "has an array of {len} elements {stride} bytes apart"
                        ));
                    }
                    inside[i].push(index(*elem)?);
                }
                HeapNode::Vec { align, elem: e, .. }
                | HeapNode::Box {
                    align, inner: e, ..
                } => {
                    if !align.is_power_of_two() || *align > 8 {
                        return Err(format!("has memory aligned to {align}"));
                    }
                    if let Some(e) = e {
                        index(*e)?;
                    }
                }
                HeapNode::Arc {
                    size, align, inner, ..
                } => {
                    // Its counts come first: 8 bytes at least.
                    if *size < 8 || !align.is_power_of_two() || *align > 8 {
                        return Err(format!("has an `Arc` of {size} bytes aligned to {align}"));
                    }
                    if let Some(e) = inner {
                        index(*e)?;
                    }
                }
                HeapNode::Table { key, value } => {
                    for s in [key, value] {
                        if !s.align.is_power_of_two() || s.align > 8 {
                            return Err(format!("has memory aligned to {}", s.align));
                        }
                        if let Some(e) = s.elem {
                            // Slots of no bytes hold no pointers: one naming
                            // a node would make the host walk a value per
                            // slot that takes no room.
                            if s.size == 0 {
                                return Err(
                                    "has a map of slots of no bytes holding pointers".to_owned()
                                );
                            }
                            index(e)?;
                        }
                    }
                }
            }
        }
        // Children before parents (Kahn's algorithm, from the leaves): a
        // node left over is on a cycle.
        let mut parents: Vec<Vec<usize>> = vec![Vec::new(); n];
        for (p, cs) in inside.iter().enumerate() {
            for &c in cs {
                parents[c].push(p);
            }
        }
        let mut waiting: Vec<usize> = inside.iter().map(Vec::len).collect();
        let mut ready: Vec<usize> = (0..n).filter(|&i| waiting[i] == 0).collect();
        let mut unfolded = vec![0u64; n];
        let mut done = 0;
        while let Some(i) = ready.pop() {
            done += 1;
            let sum = |fs: &[(u32, u32)]| {
                fs.iter()
                    .fold(0u64, |s, &(_, c)| s.saturating_add(unfolded[c as usize]))
            };
            let count = match &self.nodes[i] {
                HeapNode::Fields(fs) => sum(fs),
                HeapNode::Enum(vs) => vs.iter().map(|v| sum(v)).max().unwrap_or(0),
                HeapNode::Array { len, elem, .. } => {
                    unfolded[*elem as usize].saturating_mul(u64::from(*len))
                }
                HeapNode::Vec { .. }
                | HeapNode::Box { .. }
                | HeapNode::Arc { .. }
                | HeapNode::Table { .. } => 0,
            }
            .saturating_add(1);
            if count > Self::MAX_UNFOLDED {
                return Err(format!(
                    "unfolds to more than {} values",
                    Self::MAX_UNFOLDED
                ));
            }
            unfolded[i] = count;
            for &p in &parents[i] {
                waiting[p] -= 1;
                if waiting[p] == 0 {
                    ready.push(p);
                }
            }
        }
        if done < n {
            return Err("holds itself but through a `Vec`, `Box` or `Arc`".to_owned());
        }
        Ok(())
    }
}

/// One kind of value in a [`HeapShape`]; `u32`s naming nodes are indexes
/// into [`HeapShape::nodes`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HeapNode {
    /// A struct, tuple or closure value: the fields that hold pointers,
    /// by offset and node (the others are plain data).
    Fields(Vec<(u32, u32)>),
    /// `[T; len]` of a `T` holding pointers, `stride` bytes apart.
    Array { stride: u32, len: u32, elem: u32 },
    /// An enum: a `u32` tag at offset 0 (the variant's index), then each
    /// variant's fields that hold pointers, by offset from the enum's
    /// start and node.
    Enum(Vec<Vec<(u32, u32)>>),
    /// A `Vec<T>` (and `String`, a `Vec<u8>`): its pointer, length and
    /// capacity at offsets 0, 4 and 8; its elements `size` bytes each,
    /// aligned to `align`, each a value of node `elem` if they hold
    /// pointers themselves.
    Vec {
        size: u32,
        align: u32,
        elem: Option<u32>,
    },
    /// A `Box<T>`: its pointer at offset 0, to `size` bytes aligned to
    /// `align`, a value of node `inner` if it holds pointers itself.
    Box {
        size: u32,
        align: u32,
        inner: Option<u32>,
    },
    /// An `Arc<T>` (or `Arc<Mutex<T>>`, ..): its pointer at offset 0, to
    /// the library's `ArcInner<T>` of `size` bytes aligned to `align`
    /// (its strong count at offset 0, its weak count at 4, then the
    /// value), a value of node `inner` if it holds pointers itself. The
    /// host keeps one block per allocation, by its address, however many
    /// kept values hold a clone of it (`oxeon`'s `captures::ArcStore`).
    /// A `std::sync::Weak<T>` (`weak`) is the same pointer to the same
    /// block, 0 for `Weak::new()`'s; once the last `Arc` went, the block
    /// holds only its counts (the value was dropped).
    Arc {
        size: u32,
        align: u32,
        inner: Option<u32>,
        weak: bool,
    },
    /// A `HashMap<K, V>` (the library's, `std/std.ox`): its slots' states
    /// a `Vec<u8>` at offset 0 (0 empty, 1 holding an entry, 2 emptied),
    /// the addresses of its `cap` keys and `cap` values at offsets 12 and
    /// 16, `cap` at 20 (the states' length). Only the slots holding an
    /// entry hold values of `key`'s and `value`'s nodes.
    Table { key: Slots, value: Slots },
}

/// The keys' or values' slots of a [`HeapNode::Table`]: `size` bytes
/// each, aligned to `align`, each a value of node `elem` if they hold
/// pointers themselves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Slots {
    pub size: u32,
    pub align: u32,
    pub elem: Option<u32>,
}

impl HeapNode {
    /// The offsets of a [`HeapNode::Table`]'s fields, as the library's
    /// `HashMap` lays them out: the states (a `Vec<u8>`), keys, values
    /// and `cap`.
    pub const TABLE_STATES: u32 = 0;
    pub const TABLE_KEYS: u32 = 12;
    pub const TABLE_VALUES: u32 = 16;
    pub const TABLE_CAP: u32 = 20;
}

/// The export name of what drops a closure observer's captures
/// ([`SystemParam::Captures::drop`]).
pub fn capture_drop_name(closure: u32) -> String {
    format!("{{closure@{closure}}} drop")
}

/// The export name of a closure `plugin` adds as a system.
pub fn system_closure_name(closure: u32) -> String {
    format!("{{closure@{closure}}} system")
}

/// The export name of the global holding the address where `plugin`
/// leaves the closure system's value (its captures), a state word 8
/// bytes before it (1 once written).
pub fn system_captures_name(closure: u32) -> String {
    format!("{{closure@{closure}}} captures")
}

/// The export name of what writes a `Local<T>`'s first value
/// ([`SystemParam::Local::default`]), `T` by its host name.
pub fn local_default_name(ty: &str) -> String {
    format!("{{local {ty}}} default")
}

/// The export name of what drops a `Local<T>`'s value
/// ([`SystemParam::Local::drop`]), `T` by its host name.
pub fn local_drop_name(ty: &str) -> String {
    format!("{{local {ty}}} drop")
}

/// The [`SystemInfo::schedule`] of a function `plugin` adds with
/// `app.add_observer(..)`: it runs when the game triggers its event, not
/// in a schedule.
pub const OBSERVER: &str = "Observer";

/// The [`SystemInfo::schedule`] of a function a system observes one
/// entity with (`commands.entity(e).observe(..)`): the host adds it as an
/// observer of that entity when the command applies.
pub const ENTITY_OBSERVER: &str = "EntityObserver";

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
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CodegenOptions {
    /// Memory from a free-list allocator that reuses what's freed, kept
    /// from call to call (for a program that runs for long), in place of
    /// the per-call arena. The module exports it as `oxeon_alloc`, for the
    /// host to put things in its memory, and the host doesn't reset its
    /// heap between calls.
    pub free_list: bool,
    /// A module for a program with threads: its memory is imported and
    /// shared (each thread is an instance of the module), atomics are real
    /// atomic instructions, the free-list allocator keeps its state in
    /// memory behind a lock, each instance's stack has a limit, and running
    /// out of fuel asks the host for more (`oxeon.refuel`). Implies
    /// `free_list`.
    pub threads: bool,
    /// The `#[test]` functions (by export name, `tests::adds`): like a
    /// program's `main`, one returning `Result` reports its `Err` to the
    /// host.
    pub tests: Vec<String>,
    /// The most memory the module declares it may grow to, in bytes: a
    /// program's `max_memory`. Without it, 64 MiB, the runtime's default
    /// limit (and a mod's). Rounded down to whole pages, to at least what
    /// the module starts with and at most 4 GiB.
    pub max_memory_bytes: Option<usize>,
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
    // A module that starts threads is made again for them: until it's
    // known to, it's made as one whose memory is its own, so programs that
    // don't are unchanged.
    let output = generate_once(cx, file, res, types, own_len, options.clone());
    if output.spawns && !options.threads {
        return generate_once(
            cx,
            file,
            res,
            types,
            own_len,
            CodegenOptions {
                threads: true,
                ..options
            },
        );
    }
    output
}

fn generate_once(
    cx: &oxeon_mir::Context,
    file: &ast::SourceFile,
    res: &Resolution,
    types: &TypeckResults,
    own_len: usize,
    options: CodegenOptions,
) -> Output {
    // Threads need memory that's freed: the free-list allocator.
    let free_list = options.free_list || options.threads;
    let mut lcx = LayoutCx::new(res, &cx.adts, &types.closures);
    lcx.names = names::HostNames::new(&file.items, res, own_len);
    let (layouts, host_layouts) = collect_layouts(&file.items, res, &lcx);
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
    // What `plugin` adds, each function by its definition (so `s::tick` is
    // never the root's `tick`).
    let plan = plan(&file.items, res, types);
    // The functions systems observe one entity with.
    let entity_observers = schedule::observed(&file.items, res);
    // The schedules `plugin` adds a compiled function to: only a function's
    // own body (not a closure's, a generic instance's or a static's).
    let schedules_of = |c: &Candidate| -> Option<&Vec<String>> {
        let plan = plan.as_ref()?;
        if let Some(id) = c.closure
            && c.export_name == system_closure_name(id)
        {
            return plan.schedules.get(&SystemKey::Closure(id));
        }
        if c.closure.is_some() || !c.subst.is_empty() || c.static_init {
            return None;
        }
        plan.schedules.get(&SystemKey::Fn(c.def))
    };
    // A dependency's functions are systems only when a `plugin` adds them.
    let dependencies = dependencies(&file.items);
    let in_dependency = |c: &Candidate| {
        dependencies.is_some_and(|d| {
            c.item
                .is_some_and(|f| d.start <= f.sig.name.span.start && f.sig.name.span.end <= d.end)
        })
    };

    // Compile the ordinary functions, and each generic instance a call needs
    // (found while compiling, so the list grows). When something fails, drop
    // it (and, on the next round, its callers) and start over, until
    // nothing fails.
    let mut skipped: HashMap<Key, String> = HashMap::default();
    let (
        bodies,
        compiled,
        imports,
        ext_signatures,
        command_components,
        methods,
        observed,
        log_sites,
        table,
        indirect_types,
        strings,
        system_slots,
    ) = loop {
        let calls = RefCell::new(Instances {
            res,
            names: &lcx.names,
            own_len,
            free_list,
            threads: options.threads,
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
            ext_signatures: HashMap::default(),
            components: Vec::new(),
            methods: Vec::new(),
            observed: Vec::new(),
            log_sites: Vec::new(),
            host_layouts: layouts.keys().copied().collect(),
            types,
            traits: &cx.traits,
            vtables: HashMap::default(),
            table: Vec::new(),
            indirect_types: Vec::new(),
            strings: Vec::new(),
            string_addrs: HashMap::default(),
            statics: HashMap::default(),
            system_slots: HashMap::default(),
        });
        // A threads module's allocator tells the host when it runs out.
        if options.threads {
            calls.borrow_mut().import("out_of_memory");
        }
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
                    || options.tests.contains(&c.export_name)
                    || schedules_of(c).is_some())
            {
                let key = (Callee::System(c.def), Vec::new());
                if !skipped.contains_key(&key) {
                    calls.borrow_mut().add(key);
                }
            }
        }
        // The closures `plugin` adds as systems.
        let mut closure_systems: Vec<u32> = plan
            .iter()
            .flat_map(|p| p.schedules.keys())
            .filter_map(|k| match k {
                SystemKey::Closure(id) => Some(*id),
                SystemKey::Fn(_) => None,
            })
            .collect();
        closure_systems.sort_unstable();
        for id in closure_systems {
            let key = (Callee::ClosureSystem(id), Vec::new());
            if !skipped.contains_key(&key) {
                calls.borrow_mut().add(key);
            }
        }
        // Under the free-list allocator, the host allocates through it.
        let host_alloc = res.lang(oxeon_types::LangItem::HostAlloc);
        if free_list && let Some(def) = host_alloc {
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
                Callee::ClosureOnce(id) => {
                    closure_candidate(id, &key.1, types, &lcx).map(|mut c| {
                        c.owns_env = true;
                        c.export_name = format!("{} as dyn FnOnce", c.export_name);
                        c
                    })
                }
                Callee::StaticInit(def) => instances::static_candidate(def, types, cx, &lcx),
                Callee::Observer(id) | Callee::ClosureSystem(id) => match cx.closure(id) {
                    Some(closure) => candidates::observer_candidate(
                        id,
                        closure,
                        matches!(key.0, Callee::Observer(_)),
                        types,
                        &layouts,
                        &lcx,
                    )
                    .inspect(|c| {
                        if let Some(SystemParam::Captures { drop: Some(_), .. }) =
                            c.system.as_ref().and_then(|s| s.first())
                        {
                            calls
                                .borrow_mut()
                                .add((Callee::CaptureDrop(id), Vec::new()));
                        }
                    }),
                    None => Err("has a closure it can't find".to_owned()),
                },
                // `__dyn_drop_in_place::<T>` for a `Local<T>`, under the
                // name the system gives it (its own instance: the mod's
                // code may call the same function under its own name).
                Callee::LocalDrop => res
                    .lang(oxeon_types::LangItem::DynDropInPlace)
                    .and_then(|def| generic_fns.get(&def))
                    .ok_or_else(|| "needs `__dyn_drop_in_place`, which is missing".to_owned())
                    .and_then(|g| {
                        let subst: HashMap<DefId, Ty> = g
                            .params
                            .iter()
                            .copied()
                            .zip(key.1.iter().cloned())
                            .collect();
                        candidate(g.item, &g.prefix, res, types, &layouts, &lcx, &subst).map(
                            |mut c| {
                                if let [ty] = key.1.as_slice() {
                                    c.export_name = local_drop_name(&lcx.host_name(ty));
                                }
                                c.type_args = key.1.clone();
                                c.host_export = true;
                                c
                            },
                        )
                    }),
                Callee::CaptureDrop(id) => res
                    .lang(oxeon_types::LangItem::DynDropInPlace)
                    .and_then(|def| generic_fns.get(&def))
                    .ok_or_else(|| "needs `__dyn_drop_in_place`, which is missing".to_owned())
                    .and_then(|g| {
                        let env = Ty::Closure(id, Vec::new());
                        let subst: HashMap<DefId, Ty> =
                            g.params.iter().map(|p| (*p, env.clone())).collect();
                        candidate(g.item, &g.prefix, res, types, &layouts, &lcx, &subst).map(
                            |mut c| {
                                c.export_name = capture_drop_name(id);
                                c.type_args = vec![env];
                                c.host_export = true;
                                c
                            },
                        )
                    }),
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
                    let added = schedules_of(&c).is_some();
                    let reports = c.export_name == "main" || options.tests.contains(&c.export_name);
                    if reports && c.params.is_empty() && !added {
                        c.system = None;
                    }
                    c.ret = RetRepr::None;
                    c.reports_err = true;
                    Ok(c)
                }
                Callee::Fn(def) | Callee::Tracked(def, _) | Callee::FnAsDyn(def) => {
                    match generic_fns.get(&def) {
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
                                    c.export_name =
                                        format!("{}::<{}>", c.export_name, tys.join(", "));
                                    // What the host calls for a `Local<T>`'s
                                    // first value, under the name the system
                                    // gives it.
                                    if res.lang(oxeon_types::LangItem::LocalDefault) == Some(def)
                                        && let [ty] = key.1.as_slice()
                                    {
                                        c.export_name = local_default_name(&lcx.host_name(ty));
                                        c.host_export = true;
                                    }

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
                    }
                }
            };
            // A `#[track_caller]` instance: its call site, for its panics,
            // and a name of its own.
            let caller = match key.0 {
                Callee::Tracked(_, at) => Some(at),
                _ => None,
            };
            let as_dyn = matches!(key.0, Callee::FnAsDyn(_));
            let candidate = candidate.and_then(|mut c| {
                // A system's `Local<T>`s start from `T::default()`, which
                // the host calls: compiled with it, or the system isn't.
                if let Some(system) = &c.system {
                    for (p, ty) in system.iter().zip(&c.param_tys) {
                        if let (SystemParam::Local { drop, .. }, Ty::Ref(_, inner)) = (p, ty) {
                            calls.borrow_mut().local_default(inner)?;
                            if drop.is_some() {
                                calls.borrow_mut().local_drop(inner)?;
                            }
                        }
                    }
                }
                if let Some(at) = caller {
                    c.export_name = format!("{} @{}", c.export_name, at.start);
                }
                // A function as a `dyn Fn`: a data pointer first, which a
                // closure's body takes as its environment.
                if as_dyn {
                    if c.system.is_some() || c.reports_err {
                        return Err("is a system, used as a `dyn Fn`".to_owned());
                    }
                    c.params.insert(0, (DefId(u32::MAX), ParamRepr::Memory));
                    c.param_tys.insert(0, Ty::Ref(false, Box::new(Ty::Unit)));
                    c.data_param = true;
                    c.export_name = format!("{} as dyn Fn", c.export_name);
                }
                Ok(c)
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
                            Callee::Fn(d)
                            | Callee::System(d)
                            | Callee::Tracked(d, _)
                            | Callee::FnAsDyn(d) => res.def(*d).name.clone(),
                            Callee::StaticInit(d) => format!("static {}", res.def(*d).name),
                            Callee::Closure(id)
                            | Callee::ClosureOnce(id)
                            | Callee::ClosurePointer(id)
                            | Callee::Observer(id)
                            | Callee::ClosureSystem(id)
                            | Callee::CaptureDrop(id) => {
                                format!("closure {id}")
                            }
                            Callee::LocalDrop => "a `Local`'s drop".to_owned(),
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
                calls.ext_signatures,
                calls.components,
                calls.methods,
                calls.observed,
                calls.log_sites,
                calls.table,
                calls.indirect_types,
                calls.strings,
                calls.system_slots,
            );
        }
    };

    let mut module = Module::new();
    let mut type_section = TypeSection::new();
    let mut func_section = FunctionSection::new();
    let mut memory_section = MemorySection::new();
    let mut export_section = ExportSection::new();
    let mut code_section = CodeSection::new();
    // Functions' names (the `name` section), which Wasmtime's and
    // browsers' backtraces show, and their line tables.
    let mut names = wasm_encoder::NameMap::new();
    let mut lines = Vec::new();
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
            // An extension's function, by its declaration's signature.
            if let Some((params, results)) = ext_signatures.get(name) {
                let t = type_of(params.clone(), results.clone(), &mut type_section);
                let (module, function) = wasi
                    .split_once('/')
                    .expect("an extension's is module/function");
                import_section.import(module, function, EntityType::Function(t));
                continue;
            }
            let (params, results) = wasi_signature(wasi).expect("checked when called");
            let t = type_of(params, results, &mut type_section);
            // (`oxeon_net/tcp_connect`: Oxeon's own, from its module.)
            let import = oxeon_host::find_key(wasi).expect("checked when called");
            import_section.import(import.module.name(), import.name, EntityType::Function(t));
            continue;
        }
        let import = oxeon_host::find(oxeon_host::Module::Oxeon, name)
            .expect("emit only imports the host's functions");
        let (params, results) = signature(import);
        let t = type_of(params, results, &mut type_section);
        import_section.import(import.module.name(), name, EntityType::Function(t));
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
    // Whether the panic hook's runner is in the module (`set_hook`).
    let mut panic_hook = false;
    // Which functions may panic: one that panics, or calls one that may.
    // The others don't need their cleanups.
    let mut bodies = bodies;
    {
        let facts: Vec<(bool, Vec<u32>)> = bodies.iter().map(|b| b.throws_and_calls()).collect();
        let mut throws: Vec<bool> = facts.iter().map(|f| f.0).collect();
        let mut changed = true;
        while changed {
            changed = false;
            for (i, (_, calls)) in facts.iter().enumerate() {
                if !throws[i]
                    && calls
                        .iter()
                        .any(|&c| throws.get(c as usize).copied().unwrap_or(true))
                {
                    throws[i] = true;
                    changed = true;
                }
            }
        }
        for (b, t) in bodies.iter_mut().zip(&throws) {
            if !t {
                b.without_cleanup();
            }
        }
    }
    // After the functions (and `oxeon_call`): the unwinder, then the
    // cleanups, which the unwinder calls through the table.
    // `oxeon_call`: what `oxeon.catch` and a new thread call.
    let calls_closures =
        imports.contains(&"catch") || imports.contains(&wasi_import_name("oxeon_thread/spawn"));
    let unwind_fn = n_imports + bodies.len() as u32 + u32::from(calls_closures);
    let mut cleanups: Vec<emit::Emitted> = Vec::new();
    let mut cleanup_slots: Vec<u32> = Vec::new();
    let mut table = table;
    for b in &mut bodies {
        match b.cleanup.take() {
            Some(c) => {
                cleanup_slots.push(table.len() as u32);
                table.push(unwind_fn + 1 + cleanups.len() as u32 - n_imports);
                cleanups.push(*c);
            }
            None => cleanup_slots.push(0),
        }
    }
    // (None: nothing to unwind.)
    let unwinder = (!cleanups.is_empty()).then_some(unwind_fn);
    // A threads module's allocator and `oxeon_init` come last.
    let thread_fns = options.threads.then(|| {
        let first = match unwinder {
            Some(u) => u + 1 + cleanups.len() as u32,
            None => unwind_fn,
        };
        (first, first + 1, first + 2)
    });
    // (And `oxeon_threads_on`, after `oxeon_init`.)
    let alloc_free = thread_fns.map(|(a, f, _)| (a, f));
    for (i, (c, body)) in compiled.iter().zip(&bodies).enumerate() {
        let params = c.wasm_params();
        let results: Vec<ValType> = match c.ret {
            RetRepr::Value(s) => vec![s.val_type()],
            RetRepr::None | RetRepr::Memory => Vec::new(),
        };
        let type_index = type_of(params, results, &mut type_section);
        func_section.function(type_index);
        if c.exported() && (own(c) || c.host_export) {
            let seen = exported.entry(&c.export_name).or_default();
            *seen += 1;
            let name = match *seen {
                1 => c.export_name.clone(),
                n => format!("{}#{n}", c.export_name),
            };
            export_section.export(&name, ExportKind::Func, i as u32 + n_imports);
        }
        if free_list && Some(c.def) == res.lang(oxeon_types::LangItem::HostAlloc) {
            export_section.export("oxeon_alloc", ExportKind::Func, i as u32 + n_imports);
        }
        // `std::panic::set_hook`'s runner (compiled when it's used), which
        // the host calls on a panic.
        if c.type_args.is_empty() && Some(c.def) == res.lang(oxeon_types::LangItem::PanicHook) {
            export_section.export("oxeon_panic_hook", ExportKind::Func, i as u32 + n_imports);
            panic_hook = true;
        }
        let (function, table) =
            body.finish(n_imports, &indirect, unwinder, cleanup_slots[i], alloc_free);
        code_section.function(&function);
        let index = i as u32 + n_imports;
        names.append(index, &frame_name(c, &compiled));
        if !table.is_empty() {
            lines.push((index, table));
        }
    }
    // What `oxeon.catch` and a new thread call: the function in a table
    // slot, with its environment.
    if calls_closures {
        let type_index = type_of(vec![ValType::I32, ValType::I32], vec![], &mut type_section);
        func_section.function(type_index);
        let index = compiled.len() as u32 + n_imports;
        export_section.export("oxeon_call", ExportKind::Func, index);
        names.append(index, "oxeon_call");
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
    // The unwinder: calls each registered cleanup, innermost first, taking
    // it off the list first. A panic in a cleanup doesn't unwind again.
    if !cleanups.is_empty() {
        use wasm_encoder::Instruction as W;
        let cleanup_type = type_of(vec![ValType::I32], vec![], &mut type_section);
        func_section.function(type_of(vec![], vec![], &mut type_section));
        let mut f = wasm_encoder::Function::new([(1, ValType::I32)]);
        let m = |offset| wasm_encoder::MemArg {
            offset,
            align: 2,
            target: wasm_encoder::MemArgTarget::Memory(0),
            ordering: None,
        };
        {
            for i in [
                W::GlobalGet(emit::UNWINDING),
                W::If(wasm_encoder::BlockType::Empty),
                W::Return,
                W::End,
                W::I32Const(1),
                W::GlobalSet(emit::UNWINDING),
                W::Block(wasm_encoder::BlockType::Empty),
                W::Loop(wasm_encoder::BlockType::Empty),
                W::GlobalGet(emit::UNWIND),
                W::LocalTee(0),
                W::I32Eqz,
                W::BrIf(1),
                W::LocalGet(0),
                W::I32Load(m(0)),
                W::GlobalSet(emit::UNWIND),
                W::LocalGet(0),
                W::LocalGet(0),
                W::I32Load(m(4)),
                W::CallIndirect {
                    type_index: cleanup_type,
                    table_index: 0,
                },
                W::Br(0),
                W::End,
                W::End,
                W::I32Const(0),
                W::GlobalSet(emit::UNWINDING),
            ] {
                f.instruction(&i);
            }
        }
        f.instruction(&W::End);
        code_section.function(&f);
        // The host runs it after catching a trap Rust panics on.
        export_section.export("oxeon_unwind_run", ExportKind::Func, unwind_fn);
        names.append(unwind_fn, "oxeon_unwind_run");
        for c in &cleanups {
            func_section.function(cleanup_type);
            code_section.function(&c.finish(n_imports, &indirect, unwinder, 0, alloc_free).0);
        }
    }
    // The stack takes the first 1 MiB (as Rust's on wasm32), growing down
    // from its end; string literals come after it, then the host's data. The host grows memory
    // when it needs more room.
    // A threads module keeps its allocator's state after the literals
    // (`threads::STATE_SIZE` bytes), and its heap starts after that.
    let mut data_base = (STACK_TOP + strings.len() as u32).div_ceil(16) * 16;
    let state = data_base;
    if options.threads {
        data_base += threads::STATE_SIZE;
    }
    let minimum = u64::from(2.max(data_base.div_ceil(65536) + 1));
    let memory_type = MemoryType {
        minimum,
        maximum: Some(
            options
                .max_memory_bytes
                .map_or(MAX_MEMORY_PAGES, |b| (b as u64 / 65536).min(1 << 16))
                .max(minimum),
        ),
        memory64: false,
        // Threads share one memory: each thread's instance imports it
        // (`env.memory`), and the host makes it.
        shared: options.threads,
        page_size_log2: None,
    };
    if options.threads {
        import_section.import("env", "memory", EntityType::Memory(memory_type));
        // The allocator, and the memory's setup.
        let (alloc, free, init) = thread_fns.expect("a threads module");
        let out_of_memory = imports
            .iter()
            .position(|n| *n == "out_of_memory")
            .expect("a threads module imports `out_of_memory`") as u32;
        func_section.function(type_of(
            vec![ValType::I32, ValType::I32],
            vec![ValType::I32],
            &mut type_section,
        ));
        code_section.function(&threads::alloc_fn(state, out_of_memory));
        func_section.function(type_of(
            vec![ValType::I32, ValType::I32, ValType::I32],
            vec![],
            &mut type_section,
        ));
        code_section.function(&threads::free_fn(state));
        func_section.function(type_of(vec![], vec![], &mut type_section));
        code_section.function(&threads::init_fn(
            STACK_TOP,
            strings.len() as u32,
            state,
            data_base,
        ));
        func_section.function(type_of(vec![], vec![], &mut type_section));
        code_section.function(&threads::threads_on_fn(state));
        export_section.export("oxeon_free", ExportKind::Func, free);
        export_section.export("oxeon_init", ExportKind::Func, init);
        export_section.export("oxeon_threads_on", ExportKind::Func, init + 1);
        let _ = alloc;
    } else {
        memory_section.memory(memory_type);
    }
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
    // The list of cleanups a panic runs, and whether one is running.
    for exported in ["oxeon_unwind", "oxeon_unwinding"] {
        global_section.global(
            GlobalType {
                val_type: ValType::I32,
                mutable: true,
                shared: false,
            },
            &ConstExpr::i32_const(0),
        );
        let index = if exported == "oxeon_unwind" {
            emit::UNWIND
        } else {
            emit::UNWINDING
        };
        export_section.export(exported, ExportKind::Global, index);
    }
    // Which run of the module's `static`s is current: a `static` whose state
    // word isn't it is set again on its next use. The host moves it on when
    // it resets the heap (a mod's call, a frame), which frees what they held.
    // (A threads module's never reset: their state words count 0, 1, 2.)
    if !options.threads {
        global_section.global(
            GlobalType {
                val_type: ValType::I32,
                mutable: true,
                shared: false,
            },
            &ConstExpr::i32_const(1),
        );
        export_section.export(
            "oxeon_statics_epoch",
            ExportKind::Global,
            emit::STATICS_EPOCH,
        );
    }
    // A threads module's stack limit, set by the host for each thread.
    if options.threads {
        global_section.global(
            GlobalType {
                val_type: ValType::I32,
                mutable: true,
                shared: false,
            },
            &ConstExpr::i32_const(0),
        );
        export_section.export("oxeon_stack_limit", ExportKind::Global, emit::STACK_LIMIT);
    }
    // Where `plugin` leaves each closure system's value, for the host.
    let mut system_slots: Vec<(u32, (u32, u32))> = system_slots.into_iter().collect();
    system_slots.sort_unstable();
    for (id, (_, value)) in system_slots {
        let index = global_section.len();
        global_section.global(
            GlobalType {
                val_type: ValType::I32,
                mutable: false,
                shared: false,
            },
            &ConstExpr::i32_const(value as i32),
        );
        export_section.export(&system_captures_name(id), ExportKind::Global, index);
    }
    module.section(&type_section);
    if n_imports > 0 || options.threads {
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
    if !options.threads {
        module.section(&memory_section);
    }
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
    // (`memory.init` needs the count of data segments, before the code.)
    if options.threads && !strings.is_empty() {
        module.section(&wasm_encoder::DataCountSection { count: 1 });
    }
    module.section(&code_section);
    if !strings.is_empty() {
        let mut data = wasm_encoder::DataSection::new();
        if options.threads {
            // Copied once, by `oxeon_init`: each thread's instance would
            // copy an active segment again.
            data.passive(strings.iter().copied());
        } else {
            data.active(
                0,
                &ConstExpr::i32_const(STACK_TOP as i32),
                strings.iter().copied(),
            );
        }
        module.section(&data);
    }
    // `format!`'s messages, for the runtime that fills them in: every
    // message's pieces, in order (their indexes are the sites'). A caught
    // panic's message is filled in too, for its payload.
    // (And for the panic hook, which is given each panic's message.)
    if log_sites
        .iter()
        .any(|s| s.level == oxeon_syntax::format::Level::Format)
        || imports.contains(&"panic_message")
        || panic_hook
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
    let mut name_section = wasm_encoder::NameSection::new();
    name_section.functions(&names);
    module.section(&name_section);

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
            Callee::Fn(def) | Callee::Tracked(def, _) | Callee::FnAsDyn(def) => def,
            // Its uses' notes say so.
            Callee::StaticInit(def) => {
                notes.push(Diagnostic::note(
                    format!(
                        "`{}` isn't compiled to WebAssembly yet: it {reason}",
                        res.def(*def).name
                    ),
                    res.def(*def).name_span,
                ));
                continue;
            }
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
            // Warned about with the observed functions, and with the
            // systems `plugin` adds, below.
            Callee::Observer(_) | Callee::ClosureSystem(_) => continue,
            // The host reports a drop it can't call when the observer goes.
            Callee::CaptureDrop(id) => {
                notes.push(Diagnostic::note(
                    format!("a closure's captures won't be dropped: dropping them {reason}"),
                    oxeon_diagnostics::Span::new(*id, *id + 1),
                ));
                continue;
            }
            // The system taking the `Local` isn't compiled: its note says why.
            Callee::LocalDrop => continue,
            // A closure that can't be compiled: its caller's note says so too.
            Callee::Closure(id) | Callee::ClosureOnce(id) | Callee::ClosurePointer(id) => {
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
    // The systems' export names, by definition.
    let mut system_names: HashMap<SystemKey, String> = HashMap::default();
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
                && schedules_of(c).is_some() =>
            {
                &no_params
            }
            None => continue,
        };
        // A closure `plugin` adds as a system.
        let closure_system = c
            .closure
            .filter(|id| c.export_name == system_closure_name(*id));
        // A closure observing an entity: an observer the host adds when
        // the `observe` applies, in no schedule.
        if c.closure.is_some() && closure_system.is_none() {
            systems.push(SystemInfo {
                name: c.export_name.clone(),
                schedule: Some(ENTITY_OBSERVER.to_owned()),
                params: params.clone(),
                after: Vec::new(),
            });
            continue;
        }
        let observes_entity = own(c)
            && c.closure.is_none()
            && c.subst.is_empty()
            && !c.static_init
            && entity_observers.contains(&c.def);
        let mut schedules: Vec<String> = match (&plan, schedules_of(c)) {
            (Some(_), Some(s)) => s.clone(),
            (Some(_), None) => Vec::new(),
            (None, _) if in_dependency(c) => Vec::new(),
            (None, _) if observes_entity => Vec::new(),
            (None, _) => vec!["Update".to_owned()],
        };
        if observes_entity {
            schedules.push(ENTITY_OBSERVER.to_owned());
        }
        if schedules.is_empty() && in_dependency(c) {
            continue;
        }
        if schedules.is_empty() {
            notes.push(Diagnostic::note(
                format!(
                    "`{}` is a system, but `plugin` doesn't add it to a schedule, so it won't run",
                    c.export_name
                ),
                res.def(c.def).name_span,
            ));
        }
        // One for each schedule (`Startup` and `Update` both run it).
        let schedules: Vec<Option<String>> = match schedules.is_empty() {
            true => vec![None],
            false => schedules.into_iter().map(Some).collect(),
        };
        for schedule in schedules {
            systems.push(SystemInfo {
                name: c.export_name.clone(),
                schedule,
                params: params.clone(),
                after: Vec::new(),
            });
        }
        if let Some(id) = closure_system {
            system_names.insert(SystemKey::Closure(id), c.export_name.clone());
        } else if own(c) && c.closure.is_none() && c.subst.is_empty() {
            system_names.insert(SystemKey::Fn(c.def), c.export_name.clone());
        }
    }
    // A function `plugin` adds to a schedule that can't run as a system: a
    // warning, not just a note, since the mod otherwise silently does less.
    if let Some(plan) = &plan {
        let mut added: Vec<(SystemKey, &String)> = plan
            .schedules
            .iter()
            .flat_map(|(key, s)| s.iter().map(|s| (*key, s)))
            .collect();
        added.sort_by_key(|(key, s)| {
            let key = match key {
                SystemKey::Fn(def) => (0, def.0),
                SystemKey::Closure(id) => (1, *id),
            };
            (key, *s)
        });
        added.dedup();
        for (key, schedule) in added {
            if system_names.contains_key(&key) {
                continue;
            }
            let def = match key {
                SystemKey::Fn(def) if res.def(def).kind == DefKind::Function => def,
                SystemKey::Fn(_) => continue,
                SystemKey::Closure(id) => {
                    let why = skipped
                        .get(&(Callee::ClosureSystem(id), Vec::new()))
                        .map_or(
                            "its parameters aren't all system parameters",
                            String::as_str,
                        );
                    notes.push(
                        Diagnostic::warning(
                            format!("a closure is added to `{schedule}` but won't run: it {why}"),
                            oxeon_diagnostics::Span::new(id, id + 1),
                        )
                        .with_code("system_wont_run"),
                    );
                    continue;
                }
            };
            let name = &res.def(def).name;
            let prefix = format!("`{name}` isn't compiled to WebAssembly yet: it ");
            let why = match notes.iter().find_map(|n| n.message.strip_prefix(&prefix)) {
                Some(reason) => format!("it isn't compiled to WebAssembly yet (it {reason})"),
                None => "its parameters aren't all system parameters (`Res`, `ResMut`, `Local`, `Query`, `Commands`, `MessageReader`, `MessageWriter`, an observer's `On<E>` first), or it returns something other than `()` or `Result<(), E>`".to_owned(),
            };
            let added = match schedule.as_str() {
                OBSERVER => "added as an observer".to_owned(),
                _ => format!("added to `{schedule}`"),
            };
            notes.push(
                Diagnostic::warning(
                    format!(
                        "`{}` is {added} but won't run: {why}",
                        plan.path(key).unwrap_or(name)
                    ),
                    res.def(def).name_span,
                )
                .with_code("system_wont_run"),
            );
        }
    }
    // The functions systems observe entities with, by export name; one
    // that can't run as an observer is warned about (the host refuses
    // the command naming it).
    let observed: Vec<String> = observed
        .iter()
        .map(|observed| match *observed {
            instances::Observed::Closure(id) => {
                let name = instances::observer_name(id);
                let compiled = compiled
                    .iter()
                    .any(|c| c.closure == Some(id) && c.system.is_some());
                if !compiled {
                    let why = skipped
                        .get(&(Callee::Observer(id), Vec::new()))
                        .map_or("its parameters aren't an observer's (`On<E>` first, then system parameters)", String::as_str);
                    notes.push(
                        Diagnostic::warning(
                            format!("a closure observes an entity but won't run: it {why}"),
                            oxeon_diagnostics::Span::new(id, id + 1),
                        )
                        .with_code("system_wont_run"),
                    );
                }
                name
            }
            instances::Observed::Fn(def) => match system_names.get(&SystemKey::Fn(def)) {
            Some(name) => name.clone(),
            None => {
                let name = &res.def(def).name;
                notes.push(
                    Diagnostic::warning(
                        format!(
                            "`{name}` observes an entity (`.observe({name})`) but won't run: its parameters aren't an observer's (`On<E>` first, then system parameters), or it returns something other than `()` or `Result<(), E>`"
                        ),
                        res.def(def).name_span,
                    )
                    .with_code("system_wont_run"),
                );
                name.clone()
            }
            },
        })
        .collect();
    // How `add_systems` orders them: sorted so (with no cycle) a system
    // comes after those it runs after, and each knows which those are.
    match plan.as_ref().map(|p| (p, p.order())) {
        Some((plan, Ok(order))) => {
            let export_name = |key: &SystemKey| system_names.get(key).cloned();
            let order: Vec<String> = order.iter().filter_map(export_name).collect();
            systems.sort_by_key(|s| {
                order
                    .iter()
                    .position(|n| *n == s.name)
                    .unwrap_or(usize::MAX)
            });
            let edges: Vec<(String, String)> = plan
                .edges
                .iter()
                .filter_map(|(a, b)| Some((export_name(a)?, export_name(b)?)))
                .collect();
            for s in &mut systems {
                for (first, then) in &edges {
                    if *then == s.name && *first != s.name && !s.after.contains(first) {
                        s.after.push(first.clone());
                    }
                }
            }
            let added: HashMap<String, (String, oxeon_diagnostics::Span)> = plan
                .added
                .iter()
                .filter_map(|(def, path, span)| Some((export_name(def)?, (path.clone(), *span))))
                .collect();
            // A function chained after itself (`(f, f).chain()`): its
            // instances are ordered.
            let chained: std::collections::HashSet<&str> = edges
                .iter()
                .filter(|(a, b)| a == b)
                .map(|(a, _)| a.as_str())
                .collect();
            notes.extend(ambiguities(&systems, &added, &chained));
        }
        Some((plan, Err(cycle))) => {
            let cycle: Vec<&str> = cycle
                .iter()
                .map(|d| plan.path(*d).unwrap_or_default())
                .collect();
            notes.push(
                Diagnostic::warning(
                    format!(
                        "the systems' order has a cycle (`{}`): none of the order is kept, so they run in any order",
                        cycle.join("`, `")
                    ),
                    plan.plugin,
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
    let layouts = host_layouts;
    Output {
        lines,
        spawns: imports.contains(&wasi_import_name("oxeon_thread/spawn")),
        threads: options.threads,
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
        methods,
        observed,
        log_sites,
        notes,
    }
}

/// A function's name in backtraces, much as Rust's: `Stack::top`,
/// `first::<i32>`, `main::{{closure}}`, `Option::unwrap::<&i32>` (from the
/// library, without its module).
fn frame_name(c: &Candidate, compiled: &[Candidate]) -> String {
    let plain = |name: &str| -> String {
        // (An instance for one `#[track_caller]` call site: ` @<offset>`.)
        let name = name.split(" @").next().unwrap_or(name);
        name.strip_prefix("__oxeon_lib::")
            .unwrap_or(name)
            .to_owned()
    };
    let Some(id) = c.closure else {
        return plain(&c.export_name);
    };
    // The function it's written in.
    let around = compiled
        .iter()
        .filter_map(|f| Some((f.item?.body.as_ref()?.span, f)))
        .filter(|(span, _)| span.start <= id && id < span.end)
        .min_by_key(|(span, _)| span.end - span.start);
    match around {
        Some((_, f)) => format!("{}::{{{{closure}}}}", plain(&f.export_name)),
        None => "{{closure}}".to_owned(),
    }
}

/// The host-facing layouts of the file's non-generic structs whose fields
/// are numbers, `bool`, `char`, structs and enums like that, or `Option`s
/// of those (`Vec3` in `Transform`, `Option<Vec2>`), by struct; and those
/// layouts with the enums' and `Option`s' their fields use, by name. They
/// are made from code generation's own layouts, so the host's offsets are
/// the ones compiled code uses.
fn collect_layouts(
    items: &[ast::Item],
    res: &Resolution,
    lcx: &LayoutCx,
) -> (Layouts, Vec<Layout>) {
    let mut structs = Vec::new();
    collect_structs(items, res, &mut structs);
    let mut host = HostLayouts {
        res,
        lcx,
        option: res.lang(oxeon_types::LangItem::Option),
        string: res.lang(oxeon_types::LangItem::String),
        vec: res.lang(oxeon_types::LangItem::Vec),
        handle: res.lang(oxeon_types::LangItem::Handle),
        done: HashMap::default(),
        added: Vec::new(),
        refused: HashSet::default(),
        laying_out: HashSet::default(),
    };
    let mut by_struct = Layouts::default();
    for def in structs {
        if let Some(name) = host.adt(&Ty::Adt(def, Vec::new())) {
            by_struct.insert(def, host.done[&name].clone());
        }
    }
    let mut all: Vec<Layout> = host.done.into_values().collect();
    all.sort_by(|a, b| a.name.cmp(&b.name));
    (by_struct, all)
}

/// Each non-generic struct in `items` (and its modules).
fn collect_structs(items: &[ast::Item], res: &Resolution, out: &mut Vec<DefId>) {
    for item in items {
        match &item.kind {
            ast::ItemKind::Struct(s) if s.generics.params.is_empty() => {
                if let Some(def) = def_named(res, &s.name) {
                    out.push(def);
                }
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

/// Lays out the types the host can copy in and out, each once.
struct HostLayouts<'a, 'b> {
    res: &'a Resolution,
    lcx: &'a LayoutCx<'b>,
    option: Option<DefId>,
    string: Option<DefId>,
    vec: Option<DefId>,
    handle: Option<DefId>,
    /// Each type laid out so far, by name, with every layout its fields
    /// use.
    done: HashMap<String, Layout>,
    /// `done`'s names in the order they were added, so those laid out
    /// while a type that then can't cross was can be taken back.
    added: Vec<String>,
    /// Types that can't cross.
    refused: HashSet<Ty>,
    /// Types being laid out. One reached again holds itself, which Rust
    /// allows only through an owning indirection (a `Vec`'s elements, as
    /// `FontSource::List`'s): its field names it (the host finds the
    /// layout by name), so laying it out ends.
    laying_out: HashSet<Ty>,
}

impl HostLayouts<'_, '_> {
    /// The name the host knows a field's type by, laying it out (and what
    /// it uses) if it's a struct or an enum. `String` and `Vec<T>` (of a
    /// type that crosses) are the host's own kinds: their contents are
    /// copied in and out of the mod's memory. `None` for a type that can't
    /// cross: a reference, a pointer, a generic type other than `Option`
    /// and `Vec` (a `Box` or an `Rc` holds an address in the mod's memory
    /// the host doesn't follow), a 128-bit integer.
    fn field_type(&mut self, ty: &Ty) -> Option<String> {
        match ty {
            Ty::Int(IntTy::I128 | IntTy::U128) => None,
            Ty::Int(_) | Ty::Bool | Ty::Char | Ty::Float(_) => Some(ty.display(self.res)),
            Ty::Adt(d, args) if Some(*d) == self.string && args.is_empty() => {
                Some("String".to_owned())
            }
            Ty::Adt(d, args) if Some(*d) == self.vec => match args.as_slice() {
                [elem] => Some(format!("Vec<{}>", self.field_type(elem)?)),
                _ => None,
            },
            // A handle crosses as the id the mod holds; its asset type by
            // name.
            Ty::Adt(d, args) if Some(*d) == self.handle => match args.as_slice() {
                [asset @ Ty::Adt(_, asset_args)] if asset_args.is_empty() => {
                    Some(format!("Handle<{}>", self.lcx.host_name(asset)))
                }
                _ => None,
            },
            Ty::Adt(d, args) if args.is_empty() || Some(*d) == self.option => self.adt(ty),
            _ => None,
        }
    }

    /// A struct's or enum's layout, by name.
    fn adt(&mut self, ty: &Ty) -> Option<String> {
        // (`String`, `Vec` and handles cross as themselves, not as their
        // fields.)
        if let Ty::Adt(d, _) = ty
            && [self.string, self.vec, self.handle].contains(&Some(*d))
        {
            return None;
        }
        let name = self.lcx.host_name(ty);
        if self.done.contains_key(&name) || self.laying_out.contains(ty) {
            return Some(name);
        }
        if self.refused.contains(ty) {
            return None;
        }
        self.laying_out.insert(ty.clone());
        let mark = self.added.len();
        let layout = self.laid_out(ty, &name);
        self.laying_out.remove(ty);
        let Some(layout) = layout else {
            // What was laid out meanwhile may name it: taken back, laid
            // out again (and refused with it) if something else needs it.
            for taken in self.added.drain(mark..) {
                self.done.remove(&taken);
            }
            self.refused.insert(ty.clone());
            return None;
        };
        self.added.push(name.clone());
        self.done.insert(name.clone(), layout);
        Some(name)
    }

    /// `ty`'s layout, named `name`.
    fn laid_out(&mut self, ty: &Ty, name: &str) -> Option<Layout> {
        let laid_out = self.lcx.layout(ty).ok()?;
        let mut layout = Layout {
            name: name.to_owned(),
            size: laid_out.size,
            align: laid_out.align,
            ..Layout::default()
        };
        match &laid_out.shape {
            layout::Shape::Struct(slots) => layout.fields = self.fields(slots)?,
            layout::Shape::Enum(variants) if !variants.is_empty() => {
                for (variant, slots) in variants {
                    let fields = self.fields(slots)?;
                    layout.variants.push(VariantLayout {
                        name: self.res.def(*variant).name.clone(),
                        fields,
                    });
                }
            }
            _ => return None,
        }
        Some(layout)
    }

    fn fields(&mut self, slots: &[layout::FieldSlot]) -> Option<Vec<FieldLayout>> {
        slots
            .iter()
            .map(|slot| {
                Some(FieldLayout {
                    name: slot.name.clone(),
                    ty: self.field_type(&slot.ty)?,
                    offset: slot.offset,
                })
            })
            .collect()
    }
}

/// The most memory a module declares unless told otherwise
/// ([`CodegenOptions::max_memory_bytes`]): 64 MiB, the runtime's default
/// limit. Natively the runtime enforces its own limit too; in the browser,
/// where nothing else can, this maximum is the limit (the web backend
/// refuses modules whose maximum is above the configured one).
const MAX_MEMORY_PAGES: u64 = 1024;

/// Where the stack starts (it grows down): 1 MiB, Rust's stack on wasm32.
const STACK_TOP: u32 = 1 << 20;

type Result<T> = std::result::Result<T, String>;

#[cfg(test)]
mod tests;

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

/// The WebAssembly signature of a host function.
fn signature(import: &oxeon_host::Import) -> (Vec<ValType>, Vec<ValType>) {
    let vals = |vs: &[oxeon_host::Val]| {
        vs.iter()
            .map(|v| match v {
                oxeon_host::Val::I32 => ValType::I32,
                oxeon_host::Val::I64 => ValType::I64,
            })
            .collect()
    };
    (vals(import.params), vals(import.results))
}

/// The signature of a function a program imports from the operating
/// system (`oxeon_host`): a WASI function by its name (`fd_write`), or one
/// of Oxeon's own OS modules' as `module/function`
/// (`oxeon_net/tcp_connect`).
pub(crate) fn wasi_signature(name: &str) -> Option<(Vec<ValType>, Vec<ValType>)> {
    oxeon_host::find_key(name).map(signature)
}
