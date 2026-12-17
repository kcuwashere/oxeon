//! The web backend: the browser's own WebAssembly engine, through
//! `js-sys`. Browsers have no fuel, so only metered modules are accepted
//! (Oxeon's code generation meters every module, see [`FUEL_GLOBAL`]), and
//! a module's memory must declare a maximum within the limit.
//!
//! Programs get the operating system the browser can give
//! ([`crate::browser_os`]): output, the clocks, their arguments and
//! variables, and in-memory directories. The network and threads are
//! refused when they load.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use js_sys::{Array, Function, Object, Reflect, Uint8Array, WebAssembly};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast, JsValue};

use crate::browser_os::{BrowserOs, Memory};
use crate::{
    FUEL_GLOBAL, HostCall, OsGrants, PROVISIONAL, RuntimeConfig, RuntimeError, Value, ValueKind,
};

/// Where a program's standard output and error go
/// ([`ModInstance::set_output_sink`]): the descriptor (1 or 2) and the
/// bytes written.
pub type OutputSink = Box<dyn FnMut(u32, &[u8])>;

/// The browser compiles modules itself; this only holds the policy.
#[derive(Clone)]
pub struct Runtime {
    config: RuntimeConfig,
}

impl Runtime {
    /// The settings it was made with.
    pub fn config(&self) -> &RuntimeConfig {
        &self.config
    }

    pub fn new(config: RuntimeConfig) -> Result<Self, RuntimeError> {
        Ok(Self { config })
    }

    /// Checks a WebAssembly binary against the sandbox's rules and compiles
    /// it.
    pub fn load(&self, wasm: &[u8]) -> Result<LoadedModule, RuntimeError> {
        self.load_with(wasm, None)
    }

    /// Loads a program, whose use of the operating system is checked
    /// against `grants` (as natively), and refused where the browser can't
    /// give it: the network, threads, and WASI functions the shim lacks.
    pub fn load_program(
        &self,
        wasm: &[u8],
        grants: &OsGrants,
    ) -> Result<LoadedModule, RuntimeError> {
        self.load_with(wasm, Some(grants))
    }

    fn load_with(
        &self,
        wasm: &[u8],
        grants: Option<&OsGrants>,
    ) -> Result<LoadedModule, RuntimeError> {
        let info = ModuleInfo::read(wasm).map_err(RuntimeError::Compile)?;
        if info.threads {
            return Err(RuntimeError::Denied(
                "the program starts threads (`std::thread::spawn`), which the browser runs \
                 only with cross-origin isolation; run it with `oxeon run` instead"
                    .to_owned(),
            ));
        }
        self.config
            .capabilities
            .check(info.imports.iter().map(String::as_str))?;
        crate::check_editor(
            info.editor
                .iter()
                .map(|n| (oxeon_host::Module::Editor.name(), n.as_str())),
            false,
        )?;
        crate::check_wasi(info.os.iter().map(String::as_str), grants)?;
        if grants.is_some() {
            browser_refusals(&info.os)?;
        }
        if !info.metered {
            return Err(RuntimeError::Compile(format!(
                "the module isn't metered (it exports no `{FUEL_GLOBAL}` global), so it could run forever"
            )));
        }
        if let Some(pages) = info.memory_max {
            if pages.saturating_mul(65536) > self.config.max_memory_bytes as u64 {
                return Err(RuntimeError::Compile(format!(
                    "the module's memory may grow to {} MiB, past the limit of {} MiB",
                    (pages * 65536) >> 20,
                    self.config.max_memory_bytes >> 20
                )));
            }
        } else if info.has_memory {
            return Err(RuntimeError::Compile(
                "the module's memory has no maximum size".to_owned(),
            ));
        }
        let module = WebAssembly::Module::new(&Uint8Array::from(wasm).into())
            .map_err(|e| RuntimeError::Compile(message(&e)))?;
        Ok(LoadedModule {
            module,
            info,
            format_sites: Rc::new(crate::format_sites(wasm)),
            panics: Rc::new(crate::Panics::read(wasm)),
        })
    }

    /// Creates an isolated instance with its own memory and fuel budget.
    pub fn instantiate(&self, module: &LoadedModule) -> Result<ModInstance, RuntimeError> {
        self.instantiate_with(module, None)
    }

    /// An instance of a program (from [`Runtime::load_program`]), with
    /// the operating system `grants` allow, as the browser has it: output
    /// to the console (or [`ModInstance::set_output_sink`]), the clocks,
    /// the arguments and variables, and each directory granted as an
    /// in-memory one, empty at the start. Its input is empty.
    pub fn instantiate_program(
        &self,
        module: &LoadedModule,
        grants: &OsGrants,
    ) -> Result<ModInstance, RuntimeError> {
        self.instantiate_with(module, Some(BrowserOs::new(grants)))
    }

    fn instantiate_with(
        &self,
        module: &LoadedModule,
        os: Option<BrowserOs>,
    ) -> Result<ModInstance, RuntimeError> {
        let has_os = os.is_some();
        let state = Rc::new(RefCell::new(HostState {
            rng: Some(crate::Rng::new(self.config.random_seed)),
            format_sites: module.format_sites.clone(),
            panics: module.panics.clone(),
            recorded: crate::Recorded::new(&self.config),
            os,
            ..HostState::default()
        }));
        let (imports, mut closures) = host_functions(&state);
        if has_os {
            let wasi = wasi_functions(&state, &mut closures)?;
            Reflect::set(&imports, &crate::WASI_MODULE.into(), &wasi)
                .expect("setting a property on a new object");
            // Standard input (`std::io::stdin`), empty here as WASI's is.
            let term = Object::new();
            let s = state.clone();
            let read = Closure::<dyn FnMut(u32, u32, u32) -> i32>::new(move |_, _, read| {
                with_os(&s, |os, mem, _| os.fd_read(mem, 0, 0, 0, read))
            })
            .into_js_value();
            Reflect::set(&term, &"read".into(), &read).expect("setting a property on a new object");
            closures.push(read);
            Reflect::set(&imports, &crate::TERM_MODULE.into(), &term)
                .expect("setting a property on a new object");
        }
        let instance = WebAssembly::Instance::new(&module.module, &imports)
            .map_err(|e| RuntimeError::Instantiate(message(&e)))?;
        let exports = instance.exports();
        state.borrow_mut().exports = Some(exports.clone());
        if let Ok(memory) = Reflect::get(&exports, &"memory".into())
            && let Ok(memory) = memory.dyn_into::<WebAssembly::Memory>()
        {
            state.borrow_mut().memory = Some(memory);
        }
        if let Ok(heap) = Reflect::get(&exports, &"oxeon_heap".into())
            && let Ok(heap) = heap.dyn_into::<WebAssembly::Global>()
        {
            state.borrow_mut().heap = Some(heap);
        }
        if let Ok(fuel) = Reflect::get(&exports, &FUEL_GLOBAL.into())
            && let Ok(fuel) = fuel.dyn_into::<WebAssembly::Global>()
        {
            state.borrow_mut().fuel = Some(fuel);
        }
        let mut instance = ModInstance {
            exports,
            signatures: module.info.exports.clone(),
            state,
            _closures: closures,
            fuel: self.config.fuel_per_instance,
        };
        instance.refuel()?;
        Ok(instance)
    }
}

pub struct LoadedModule {
    module: WebAssembly::Module,
    info: ModuleInfo,
    /// The messages its `format!` calls fill in.
    format_sites: Rc<Vec<Vec<oxeon_syntax::format::Piece>>>,
    /// Each panic's text before its message, for a panic hook.
    panics: Rc<crate::Panics>,
}

impl LoadedModule {
    /// Whether it makes the editor's calls: never, as the browser refuses
    /// a module importing them.
    pub fn calls_editor(&self) -> bool {
        false
    }

    /// Whether it exports a command's handler: never, as the browser runs
    /// no editor plugin.
    pub fn exports_unit_fn(&self, _name: &str) -> bool {
        false
    }
}

/// What the sandbox needs to know about a module, read from its binary
/// (JavaScript doesn't show a function's parameter types).
#[derive(Clone, Default)]
struct ModuleInfo {
    exports: HashMap<String, (Vec<ValueKind>, Vec<ValueKind>)>,
    metered: bool,
    has_memory: bool,
    memory_max: Option<u64>,
    /// The names of the host functions it imports from `oxeon`.
    imports: Vec<String>,
    /// What it imports of the operating system: WASI's functions by name,
    /// the network's and threads' as `module/name`.
    os: Vec<String>,
    /// Whether it imports a memory its threads share (`std::thread`).
    threads: bool,
    /// The editor's calls it imports (`oxeon_editor`), which the browser
    /// never gives.
    editor: Vec<String>,
}

impl ModuleInfo {
    fn read(wasm: &[u8]) -> Result<Self, String> {
        use wasmparser::{CompositeInnerType, ExternalKind, Parser, Payload, TypeRef, ValType};
        let kind = |t: &ValType| match t {
            ValType::I32 => Ok(ValueKind::I32),
            ValType::I64 => Ok(ValueKind::I64),
            ValType::F32 => Ok(ValueKind::F32),
            ValType::F64 => Ok(ValueKind::F64),
            other => Err(format!("a function uses the type `{other}`")),
        };
        let mut info = ModuleInfo::default();
        let mut types = Vec::new();
        let mut funcs = Vec::new();
        for payload in Parser::new(0).parse_all(wasm) {
            match payload.map_err(|e| e.to_string())? {
                Payload::TypeSection(reader) => {
                    for group in reader {
                        for sub in group.map_err(|e| e.to_string())?.into_types() {
                            types.push(match sub.composite_type.inner {
                                CompositeInnerType::Func(f) => Some(f),
                                _ => None,
                            });
                        }
                    }
                }
                Payload::ImportSection(reader) => {
                    for import in reader.into_imports() {
                        let import = import.map_err(|e| e.to_string())?;
                        match import.module {
                            "oxeon" => info.imports.push(import.name.to_owned()),
                            crate::WASI_MODULE => info.os.push(import.name.to_owned()),
                            crate::NET_MODULE
                            | crate::THREAD_MODULE
                            | crate::PROCESS_MODULE
                            | crate::TERM_MODULE => {
                                info.os.push(format!("{}/{}", import.module, import.name));
                            }
                            m if oxeon_host::extension_of(m).is_some() => {
                                info.os.push(format!("{}/{}", import.module, import.name));
                            }
                            m if m == oxeon_host::Module::Editor.name() => {
                                info.editor.push(import.name.to_owned());
                            }
                            _ => {}
                        }
                        if import.module == "env" && import.name == "memory" {
                            info.threads = true;
                        }
                        match import.ty {
                            TypeRef::Func(t) | TypeRef::FuncExact(t) => funcs.push(t),
                            TypeRef::Memory(m) => {
                                info.has_memory = true;
                                info.memory_max = m.maximum;
                            }
                            _ => {}
                        }
                    }
                }
                Payload::FunctionSection(reader) => {
                    for t in reader {
                        funcs.push(t.map_err(|e| e.to_string())?);
                    }
                }
                Payload::MemorySection(reader) => {
                    for m in reader {
                        info.has_memory = true;
                        info.memory_max = m.map_err(|e| e.to_string())?.maximum;
                    }
                }
                Payload::ExportSection(reader) => {
                    for export in reader {
                        let export = export.map_err(|e| e.to_string())?;
                        match export.kind {
                            ExternalKind::Func => {
                                let Some(Some(ty)) = funcs
                                    .get(export.index as usize)
                                    .and_then(|t| types.get(*t as usize))
                                else {
                                    continue;
                                };
                                let params =
                                    ty.params().iter().map(kind).collect::<Result<_, _>>()?;
                                let results =
                                    ty.results().iter().map(kind).collect::<Result<_, _>>()?;
                                info.exports
                                    .insert(export.name.to_owned(), (params, results));
                            }
                            ExternalKind::Global if export.name == FUEL_GLOBAL => {
                                info.metered = true;
                            }
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
        }
        Ok(info)
    }
}

pub struct ModInstance {
    exports: Object,
    signatures: HashMap<String, (Vec<ValueKind>, Vec<ValueKind>)>,
    state: Rc<RefCell<HostState>>,
    /// The host functions the module imported, kept alive while it runs.
    _closures: Vec<JsValue>,
    /// The fuel budget [`ModInstance::refuel`] restores.
    fuel: u64,
}

// The host state holds the instance's exports (for `catch`), and the
// instance's imports hold the host state: a cycle JavaScript's collector
// can't see through. Dropping the instance breaks it, so the instance and
// its memory can be freed.
impl Drop for ModInstance {
    fn drop(&mut self) {
        if let Ok(mut state) = self.state.try_borrow_mut() {
            state.exports = None;
        }
    }
}

// SAFETY: without the `atomics` target feature, a wasm32 program has one
// thread, so these JavaScript handles are never used from another thread.
// The host (a Bevy resource) needs `Send` and `Sync` to hold them.
#[cfg(not(target_feature = "atomics"))]
unsafe impl Send for ModInstance {}
#[cfg(not(target_feature = "atomics"))]
unsafe impl Sync for ModInstance {}
#[cfg(not(target_feature = "atomics"))]
unsafe impl Send for LoadedModule {}
#[cfg(not(target_feature = "atomics"))]
unsafe impl Sync for LoadedModule {}

impl ModInstance {
    /// Calls an exported `fn() -> i32`.
    pub fn call_i32(&mut self, name: &str) -> Result<i32, RuntimeError> {
        match self.call(name, &[])?.as_slice() {
            [Value::I32(v)] => Ok(*v),
            _ => Err(RuntimeError::MissingExport(name.to_owned())),
        }
    }

    /// Calls an exported function with numeric arguments.
    pub fn call(&mut self, name: &str, args: &[Value]) -> Result<Vec<Value>, RuntimeError> {
        let missing = || RuntimeError::MissingExport(name.to_owned());
        let (params, results) = self.signatures.get(name).cloned().ok_or_else(missing)?;
        if params.len() != args.len() || params.iter().zip(args).any(|(p, a)| *p != a.kind()) {
            return Err(missing());
        }
        let func: Function = Reflect::get(&self.exports, &name.into())
            .ok()
            .and_then(|f| f.dyn_into().ok())
            .ok_or_else(missing)?;
        let js_args: Array = args.iter().map(|a| to_js(*a)).collect();
        let stack = self.global_i32(crate::STACK_GLOBAL);
        let result = func.apply(&JsValue::NULL, &js_args);
        flush_console(&mut self.state.borrow_mut(), true);
        // A trap leaves the stack where it was: back to where the call
        // started, for the next call.
        let overflowed = result.is_err()
            && stack.is_some()
            && self
                .global_i32(crate::STACK_GLOBAL)
                .is_some_and(|sp| sp < 0);
        if let Err(e) = &result {
            // A panic that nothing caught still runs the drops of the
            // frames it leaves (a trap Rust panics on, here: a panic ran
            // them already), as Rust unwinds out of `main`.
            let unwinding = self.global_i32(crate::UNWINDING_GLOBAL) == Some(1);
            let catchable = crate::catchable(
                panic_trap(&message(e)),
                self.fuel_left().is_some_and(|f| f < 0),
                unwinding,
                &self.state.borrow().calls,
            );
            if !overflowed
                && catchable
                && let Some(unwind) = Reflect::get(&self.exports, &crate::UNWIND_EXPORT.into())
                    .ok()
                    .and_then(|f| f.dyn_into::<Function>().ok())
            {
                let _ = unwind.call0(&JsValue::NULL);
            }
            self.set_global_i32(crate::UNWIND_GLOBAL, 0);
            self.set_global_i32(crate::UNWINDING_GLOBAL, 0);
            if let Some(sp) = stack {
                self.set_global_i32(crate::STACK_GLOBAL, sp);
            }
        }
        if let Some(error) = self.state.borrow_mut().error.take() {
            return Err(RuntimeError::Trap(error));
        }
        let result = match result {
            Ok(r) => r,
            Err(e) => {
                let out_of_memory = HostCall::out_of_memory_in(&self.state.borrow().calls);
                if let Some(code) = HostCall::exit_in(&self.state.borrow().calls) {
                    return Err(RuntimeError::Exit(code));
                }
                if HostCall::aborted_in(&self.state.borrow().calls) {
                    return Err(RuntimeError::Aborted);
                }
                return Err(if self.fuel_left().is_some_and(|f| f < 0) {
                    RuntimeError::OutOfFuel
                } else if let Some(bytes) = out_of_memory {
                    RuntimeError::OutOfMemory(bytes)
                } else if overflowed {
                    RuntimeError::Trap(crate::STACK_OVERFLOW.to_owned())
                } else {
                    RuntimeError::Trap(crate::trap_message(&message(&e)))
                });
            }
        };
        match results.as_slice() {
            [] => Ok(Vec::new()),
            [kind] => Ok(vec![from_js(&result, *kind).ok_or_else(missing)?]),
            kinds => {
                let values: Array = result.dyn_into().map_err(|_| missing())?;
                kinds
                    .iter()
                    .enumerate()
                    .map(|(i, k)| from_js(&values.get(i as u32), *k).ok_or_else(missing))
                    .collect()
            }
        }
    }

    /// The parameter kinds of an exported function.
    pub fn params(&mut self, name: &str) -> Option<Vec<ValueKind>> {
        self.signatures.get(name).map(|(p, _)| p.clone())
    }

    /// Restores the full fuel budget, e.g. before each system call, so one
    /// call can't use up the budget of the next.
    pub fn refuel(&mut self) -> Result<(), RuntimeError> {
        self.refuel_with(self.fuel)
    }

    /// Gives the next call `fuel` (at most the full budget).
    pub fn refuel_with(&mut self, fuel: u64) -> Result<(), RuntimeError> {
        let fuel = fuel.min(self.fuel);
        let global = self.global(FUEL_GLOBAL).ok_or_else(|| {
            RuntimeError::Instantiate(format!("the module has no `{FUEL_GLOBAL}`"))
        })?;
        global.set_value(&JsValue::from(fuel.min(i64::MAX as u64) as i64));
        Ok(())
    }

    /// Whether the module keeps its memory from call to call (it exports
    /// [`crate::ALLOC_EXPORT`]): its heap mustn't be reset between calls.
    pub fn keeps_heap(&mut self) -> bool {
        Reflect::get(&self.exports, &crate::ALLOC_EXPORT.into())
            .ok()
            .and_then(|f| f.dyn_into::<Function>().ok())
            .is_some()
    }

    /// The full budget [`ModInstance::refuel`] gives.
    pub fn fuel_budget(&self) -> u64 {
        self.fuel
    }

    /// Writes into the module's exported memory, growing it if needed.
    pub fn write_memory(&mut self, offset: usize, bytes: &[u8]) -> Result<(), RuntimeError> {
        let memory = self.memory()?;
        let needed = (offset + bytes.len()).div_ceil(65536) as u32;
        let have = byte_len(&memory) / 65536;
        if needed > have {
            // `grow` throws past the maximum: call it so the error is caught.
            let grow: Function = Reflect::get(&memory, &"grow".into())
                .ok()
                .and_then(|f| f.dyn_into().ok())
                .ok_or_else(|| RuntimeError::Memory("the memory can't grow".to_owned()))?;
            grow.call1(&memory, &JsValue::from(needed - have))
                .map_err(|e| RuntimeError::Memory(message(&e)))?;
        }
        let view = Uint8Array::new(&memory.buffer());
        view.subarray(offset as u32, (offset + bytes.len()) as u32)
            .copy_from(bytes);
        Ok(())
    }

    /// Reads from the module's exported memory.
    pub fn read_memory(&mut self, offset: usize, len: usize) -> Result<Vec<u8>, RuntimeError> {
        let memory = self.memory()?;
        if offset + len > byte_len(&memory) as usize {
            return Err(RuntimeError::Memory(
                "a read past the end of memory".to_owned(),
            ));
        }
        let mut bytes = vec![0; len];
        Uint8Array::new(&memory.buffer())
            .subarray(offset as u32, (offset + len) as u32)
            .copy_to(&mut bytes);
        Ok(bytes)
    }

    /// The host calls made since the last time, oldest first. Provisional
    /// entity ids start again from zero after this.
    pub fn take_host_calls(&mut self) -> Vec<HostCall> {
        let mut state = self.state.borrow_mut();
        state.next_provisional = 0;
        state.recorded.reset();
        state.log_args.clear();
        state.saved_log_args.clear();
        std::mem::take(&mut state.calls)
    }

    /// Sends a program's standard output and error (what it writes with
    /// `std::io::stdout()` and `stderr()`) to `sink` as they're written,
    /// instead of the console; `None` sends them to the console again.
    pub fn set_output_sink(&mut self, sink: Option<OutputSink>) {
        self.state.borrow_mut().output_sink = sink;
    }

    /// Sends logged messages to `sink` as they're logged, instead of
    /// recording them as [`HostCall::Log`]s; `None` records them again.
    /// Panics are still recorded.
    pub fn set_log_sink(&mut self, sink: Option<crate::LogSink>) {
        self.state.borrow_mut().log_sink = sink;
    }

    /// The game's methods the mod's next calls reach through
    /// `oxeon.call_method` ([`crate::MethodCalls`]); `None` takes them away
    /// (a call then fails, saying so).
    pub fn set_methods(&mut self, methods: Option<crate::MethodCalls>) {
        self.state.borrow_mut().methods = methods;
    }

    /// Runs `f` and gives `editor` back unused: the browser refuses a
    /// module importing the editor's calls when it loads, so none is made
    /// (the native runtime's `with_editor` lends it to them).
    pub fn with_editor<E: crate::EditorCall, T>(
        &mut self,
        editor: E,
        f: impl FnOnce(&mut ModInstance) -> T,
    ) -> (T, E) {
        (f(self), editor)
    }

    /// A door no call reaches: the browser refuses a module importing the
    /// editor's calls (the native runtime's lends what answers them).
    pub fn editor_door(&self) -> crate::EditorDoor {
        crate::EditorDoor::default()
    }

    /// Never: the browser has no machine to wait on.
    pub fn is_async(&self) -> bool {
        false
    }

    /// Sets an exported mutable `i32` global; false if the module has none.
    pub fn set_global_i32(&mut self, name: &str, value: i32) -> bool {
        match self.global(name) {
            Some(global) => {
                global.set_value(&JsValue::from(value));
                true
            }
            None => false,
        }
    }

    /// Starts the module's heap again at `heap`, freeing everything it
    /// held (the arena between a mod's calls, or a program's frames), and
    /// with it its `static`s: their next use sets them again
    /// (`oxeon_statics_epoch` moves on, never to 0, which is "never set").
    pub fn reset_heap(&mut self, heap: i32) {
        self.set_global_i32("oxeon_heap", heap);
        if let Some(epoch) = self.global_i32("oxeon_statics_epoch") {
            let next = epoch.wrapping_add(1);
            self.set_global_i32("oxeon_statics_epoch", if next == 0 { 1 } else { next });
        }
    }

    /// The value of an exported `i32` global, if the module has one.
    pub fn global_i32(&mut self, name: &str) -> Option<i32> {
        self.global(name)?.value().as_f64().map(|v| v as i32)
    }

    /// What's left of the call's budget.
    pub fn remaining_fuel(&mut self) -> u64 {
        self.fuel_left().unwrap_or(0).max(0) as u64
    }

    fn fuel_left(&self) -> Option<i64> {
        i64::try_from(self.global(FUEL_GLOBAL)?.value()).ok()
    }

    fn global(&self, name: &str) -> Option<WebAssembly::Global> {
        Reflect::get(&self.exports, &name.into())
            .ok()?
            .dyn_into()
            .ok()
    }

    fn memory(&self) -> Result<WebAssembly::Memory, RuntimeError> {
        self.state
            .borrow()
            .memory
            .clone()
            .ok_or_else(|| RuntimeError::Memory("the module doesn't export `memory`".to_owned()))
    }
}

/// Per-instance host state, shared with the host functions.
#[derive(Default)]
struct HostState {
    calls: Vec<HostCall>,
    next_provisional: u64,
    /// The arguments of the log message being sent.
    log_args: Vec<(u32, u64)>,
    /// Where logged messages go as they're logged, if not into `calls`.
    log_sink: Option<crate::LogSink>,
    /// The game's methods, while a system runs.
    methods: Option<crate::MethodCalls>,
    /// Arguments set aside by `log_save` while a message formats a value
    /// with messages of its own (your `fmt`); `log_restore` brings them back.
    saved_log_args: Vec<Vec<(u32, u64)>>,
    rng: Option<crate::Rng>,
    memory: Option<WebAssembly::Memory>,
    /// The mod's heap pointer, for `format!`'s text.
    heap: Option<WebAssembly::Global>,
    format_sites: Rc<Vec<Vec<oxeon_syntax::format::Piece>>>,
    /// Each panic's text before its message, for a panic hook.
    panics: Rc<crate::Panics>,
    /// A host function's failure (a pointer outside memory, say), reported
    /// as a trap when the call returns.
    error: Option<String>,
    /// The instance's exports, for `catch` to call back into it.
    exports: Option<Object>,
    /// The panic `catch` caught last: its site and arguments.
    caught: Option<crate::Caught>,
    /// Where each caught panic's message without arguments was written,
    /// in a module that keeps its memory.
    static_messages: std::collections::HashMap<String, u32>,
    /// The module's fuel count, which recorded calls charge.
    fuel: Option<WebAssembly::Global>,
    /// What the call has recorded so far, against its limits.
    recorded: crate::Recorded,
    /// The program's panic hook is running (a panic in it isn't given to
    /// it again).
    in_panic_hook: bool,
    /// A program's operating system; `None` for a mod.
    os: Option<BrowserOs>,
    /// Where a program's output goes, if not to the console.
    output_sink: Option<OutputSink>,
    /// Output to the console not yet ended by a line break: standard
    /// output's, then error's.
    console: [Vec<u8>; 2],
}

impl HostState {
    /// Counts a call that records something for the host and copies
    /// `bytes` of the mod's memory, before anything is copied, and charges
    /// its fuel ([`crate::host_call_fuel`]); the module traps at its next
    /// count if that leaves it below zero. `false` if it goes over the
    /// call's limits: nothing is recorded, and the call fails when it
    /// returns.
    fn record(&mut self, bytes: usize) -> bool {
        if let Err(e) = self.recorded.add(bytes) {
            self.error.get_or_insert(e);
            return false;
        }
        self.charge(bytes);
        true
    }

    /// Charges the fuel of a host call that copies `bytes` of the mod's
    /// memory ([`crate::host_call_fuel`]).
    fn charge(&mut self, bytes: usize) {
        if let Some(fuel) = &self.fuel
            && let Ok(left) = i64::try_from(fuel.value())
        {
            let left = left.saturating_sub(crate::host_call_fuel(bytes));
            fuel.set_value(&JsValue::from(left));
        }
    }

    /// Puts `bytes` on the call's arena, past its heap pointer (growing the
    /// memory if needed): their address.
    fn write_arena(&mut self, bytes: &[u8]) -> Option<u32> {
        let memory = self.memory.as_ref()?;
        let heap = self.heap.as_ref()?;
        let top = heap.value().as_f64()? as u32;
        let ptr = crate::format_address(top);
        let end = ptr.checked_add(bytes.len() as u32)?;
        let have = byte_len(memory);
        if end > have {
            let grow: Function = Reflect::get(memory, &"grow".into()).ok()?.dyn_into().ok()?;
            grow.call1(memory, &JsValue::from((end - have).div_ceil(65536)))
                .ok()?;
        }
        Uint8Array::new(&memory.buffer())
            .subarray(ptr, end)
            .copy_from(bytes);
        heap.set_value(&JsValue::from(end as i32));
        Some(ptr)
    }

    /// Copies `len` bytes at `ptr` out of the mod's memory.
    fn copy_out(&mut self, ptr: u32, len: u32) -> Option<Vec<u8>> {
        let memory = self.memory.as_ref()?;
        let end = ptr.checked_add(len)?;
        if end > byte_len(memory) {
            self.error = Some("a value outside the mod's memory".to_owned());
            return None;
        }
        let mut bytes = vec![0; len as usize];
        Uint8Array::new(&memory.buffer())
            .subarray(ptr, end)
            .copy_to(&mut bytes);
        Some(bytes)
    }
}

/// The `oxeon` module mods import from, as JavaScript functions. Every
/// function only records a [`HostCall`], so the mod can't reach the game
/// (or the page) directly.
/// Puts `bytes` on the mod's heap: their address. A module with the
/// free-list allocator gives the block, so the text can be freed with the
/// rest. The allocator is the module's code, which may call the host in
/// turn (to report it's out of memory, say), so no borrow of the state is
/// held while it runs.
fn write_heap(s: &Rc<RefCell<HostState>>, bytes: &[u8]) -> Option<u32> {
    let alloc = s
        .borrow()
        .exports
        .as_ref()
        .and_then(|exports| Reflect::get(exports, &crate::ALLOC_EXPORT.into()).ok())
        .and_then(|alloc| alloc.dyn_into::<Function>().ok());
    let Some(alloc) = alloc else {
        return s.borrow_mut().write_arena(bytes);
    };
    let ptr = alloc
        .call1(&JsValue::NULL, &JsValue::from(bytes.len() as u32))
        .ok()?
        .as_f64()? as u32;
    let state = s.borrow();
    let memory = state.memory.as_ref()?;
    let end = ptr.checked_add(bytes.len() as u32)?;
    if end > byte_len(memory) {
        return None;
    }
    Uint8Array::new(&memory.buffer())
        .subarray(ptr, end)
        .copy_from(bytes);
    Some(ptr)
}

fn host_functions(state: &Rc<RefCell<HostState>>) -> (Object, Vec<JsValue>) {
    let oxeon = Object::new();
    let mut closures = Vec::new();
    let mut add = |name: &str, f: JsValue| {
        Reflect::set(&oxeon, &name.into(), &f).expect("setting a property on a new object");
        closures.push(f);
    };
    let s = state.clone();
    add(
        "spawn",
        Closure::<dyn FnMut() -> u64>::new(move || {
            let mut state = s.borrow_mut();
            let id = PROVISIONAL | state.next_provisional;
            state.next_provisional += 1;
            if state.record(0) {
                state.calls.push(HostCall::Spawn(id));
            }
            id
        })
        .into_js_value(),
    );
    let s = state.clone();
    add(
        "insert",
        Closure::<dyn FnMut(u64, u32, u32, u32)>::new(move |entity, component, ptr, len| {
            let mut state = s.borrow_mut();
            if !state.record(len as usize) {
                return;
            }
            // Copy now: the mod may reuse that memory before the call ends.
            if let Some(bytes) = state.copy_out(ptr, len) {
                state.calls.push(HostCall::Insert {
                    entity,
                    component: component & !oxeon_host::JOINS_BUNDLE,
                    bytes,
                    joins: component & oxeon_host::JOINS_BUNDLE != 0,
                });
            }
        })
        .into_js_value(),
    );
    let s = state.clone();
    add(
        "write",
        Closure::<dyn FnMut(u32, u32, u32)>::new(move |ty, ptr, len| {
            let mut state = s.borrow_mut();
            if !state.record(len as usize) {
                return;
            }
            if let Some(bytes) = state.copy_out(ptr, len) {
                state.calls.push(HostCall::Write { ty, bytes });
            }
        })
        .into_js_value(),
    );
    let s = state.clone();
    add(
        "trigger",
        Closure::<dyn FnMut(u32, u32, u32)>::new(move |ty, ptr, len| {
            let mut state = s.borrow_mut();
            if !state.record(len as usize) {
                return;
            }
            if let Some(bytes) = state.copy_out(ptr, len) {
                state.calls.push(HostCall::Trigger { ty, bytes });
            }
        })
        .into_js_value(),
    );
    let s = state.clone();
    add(
        "load_asset",
        Closure::<dyn FnMut(u32, u32, u32) -> u64>::new(move |ty, ptr, len| {
            let mut state = s.borrow_mut();
            if !state.record(len as usize) {
                return 0;
            }
            let Some(path) = state.copy_out(ptr, len) else {
                return 0;
            };
            let id = oxeon_host::asset_id(&path);
            state.calls.push(HostCall::LoadAsset { ty, id, path });
            id
        })
        .into_js_value(),
    );
    let s = state.clone();
    add(
        "call_method",
        Closure::<dyn FnMut(u32, u32, u32) -> u64>::new(move |method, args, ret| {
            // Nothing of the state is borrowed while the game's code runs.
            let (methods, memory) = {
                let mut state = s.borrow_mut();
                state.charge(0);
                (state.methods.take(), state.memory.clone())
            };
            let (Some(mut methods), Some(memory)) = (methods, memory) else {
                s.borrow_mut().error.get_or_insert_with(|| {
                    "the game's methods can't be called here (only from a system)".to_owned()
                });
                return 0;
            };
            let mut memory = MethodMemory { memory, read: 0 };
            let result = methods(method, &mut memory, args, ret);
            let mut state = s.borrow_mut();
            state.methods = Some(methods);
            // What it read of the mod's memory costs fuel, as a copy does.
            state.charge(memory.read);
            result.unwrap_or_else(|e| {
                state.error.get_or_insert(e);
                0
            })
        })
        .into_js_value(),
    );
    let s = state.clone();
    add(
        "init_resource",
        Closure::<dyn FnMut(u32)>::new(move |ty| {
            let mut state = s.borrow_mut();
            if state.record(0) {
                state.calls.push(HostCall::InitResource { ty });
            }
        })
        .into_js_value(),
    );
    let s = state.clone();
    add(
        "insert_resource",
        Closure::<dyn FnMut(u32, u32, u32)>::new(move |ty, ptr, len| {
            let mut state = s.borrow_mut();
            if !state.record(len as usize) {
                return;
            }
            if let Some(bytes) = state.copy_out(ptr, len) {
                state.calls.push(HostCall::InsertResource { ty, bytes });
            }
        })
        .into_js_value(),
    );
    let s = state.clone();
    add(
        "random",
        Closure::<dyn FnMut() -> u64>::new(move || {
            s.borrow_mut()
                .rng
                .get_or_insert_with(|| crate::Rng::new(None))
                .next()
        })
        .into_js_value(),
    );
    let s = state.clone();
    add(
        "log_arg",
        Closure::<dyn FnMut(u32, u64)>::new(move |kind, bits| {
            let mut state = s.borrow_mut();
            let text = crate::text_at(kind, bits).and_then(|(ptr, len)| state.copy_out(ptr, len));
            crate::push_log_arg(&mut state.log_args, kind, bits, text);
        })
        .into_js_value(),
    );
    let s = state.clone();
    add(
        "format",
        Closure::<dyn FnMut(u32) -> u64>::new(move |site| {
            let text = {
                let mut state = s.borrow_mut();
                let args = std::mem::take(&mut state.log_args);
                state
                    .format_sites
                    .get(site as usize)
                    .map(|pieces| oxeon_syntax::format::render(pieces, &args))
                    .unwrap_or_default()
            };
            match write_heap(&s, text.as_bytes()) {
                Some(ptr) => ptr as u64 | (text.len() as u64) << 32,
                None => {
                    let mut state = s.borrow_mut();
                    state
                        .error
                        .get_or_insert_with(|| "`format!` couldn't store its text".to_owned());
                    0
                }
            }
        })
        .into_js_value(),
    );
    let s = state.clone();
    add(
        "panic_message",
        Closure::<dyn FnMut() -> u64>::new(move || {
            let (text, formatted) = {
                let mut state = s.borrow_mut();
                let caught = state.caught.take();
                crate::caught_message(&state.format_sites, caught)
            };
            // A message without arguments is a `&'static str`, never
            // freed: in a module that keeps its memory (the free-list
            // allocator), each is written once, however often it's caught.
            let interned = !formatted
                && s.borrow().exports.as_ref().is_some_and(|e| {
                    Reflect::get(e, &crate::ALLOC_EXPORT.into()).is_ok_and(|f| f.is_function())
                });
            let known = s.borrow().static_messages.get(&text).copied();
            let ptr = match known {
                Some(ptr) if interned => Some(ptr),
                _ => write_heap(&s, text.as_bytes()),
            };
            if interned && let Some(ptr) = ptr {
                s.borrow_mut().static_messages.insert(text.clone(), ptr);
            }
            match ptr {
                Some(ptr) => crate::panic_message_bits(ptr, text.len(), formatted),
                None => {
                    s.borrow_mut().error.get_or_insert_with(|| {
                        "a caught panic's message couldn't be stored".to_owned()
                    });
                    0
                }
            }
        })
        .into_js_value(),
    );
    let s = state.clone();
    add(
        "log_save",
        Closure::<dyn FnMut()>::new(move || {
            let mut state = s.borrow_mut();
            let args = std::mem::take(&mut state.log_args);
            state.saved_log_args.push(args);
        })
        .into_js_value(),
    );
    let s = state.clone();
    add(
        "log_restore",
        Closure::<dyn FnMut()>::new(move || {
            let mut state = s.borrow_mut();
            state.log_args = state.saved_log_args.pop().unwrap_or_default();
        })
        .into_js_value(),
    );
    let s = state.clone();
    add(
        "log",
        Closure::<dyn FnMut(u32)>::new(move |site| {
            let mut state = s.borrow_mut();
            // Kept for the host to show after the call, unless it's shown
            // as it's logged.
            if state.log_sink.is_none() {
                let bytes = state.log_args.len() * size_of::<(u32, u64)>();
                if !state.record(bytes) {
                    state.log_args.clear();
                    return;
                }
            }
            let args = std::mem::take(&mut state.log_args);
            match &mut state.log_sink {
                Some(sink) => sink(site, &args),
                None => state.calls.push(HostCall::Log { site, args }),
            }
        })
        .into_js_value(),
    );
    let s = state.clone();
    add(
        "panic",
        Closure::<dyn FnMut(u32)>::new(move |site| {
            let (text, hook, at) = {
                let mut state = s.borrow_mut();
                let args = std::mem::take(&mut state.log_args);
                let text = (!state.in_panic_hook)
                    .then(|| {
                        state
                            .format_sites
                            .get(site as usize)
                            .map(|pieces| oxeon_syntax::format::render(pieces, &args))
                    })
                    .flatten()
                    .map(|message| crate::panic_text(&state.panics, site, message));
                let at = state.calls.len();
                state.calls.push(HostCall::Panic { site, args });
                let hook = state
                    .exports
                    .as_ref()
                    .and_then(|e| Reflect::get(e, &crate::PANIC_HOOK_EXPORT.into()).ok())
                    .and_then(|f| f.dyn_into::<Function>().ok());
                (text, hook, at)
            };
            // The program's panic hook, if it has one, shows it. (A panic in
            // the hook isn't given to it again.) No borrow is held while it
            // runs: it calls the host too.
            let (Some(text), Some(hook)) = (text, hook) else {
                return;
            };
            let Some(ptr) = write_heap(&s, text.as_bytes()) else {
                return;
            };
            s.borrow_mut().in_panic_hook = true;
            let bits = (ptr as u64 | (text.len() as u64) << 32) as i64;
            let ran = hook.call1(&JsValue::NULL, &js_sys::BigInt::from(bits).into());
            s.borrow_mut().in_panic_hook = false;
            match ran {
                // (Right after the panic: what the hook logged comes after it.)
                Ok(v) if v.as_f64() == Some(1.0) => {
                    s.borrow_mut().calls.insert(at + 1, HostCall::PanicHooked);
                }
                Ok(_) => {}
                // A panic in the hook: it traps on, as the panic would.
                Err(e) => wasm_bindgen::throw_val(e),
            }
        })
        .into_js_value(),
    );
    let s = state.clone();
    add(
        "catch",
        // `Fn`, not `FnMut`: a `catch_unwind` inside another calls it again
        // while it runs.
        Closure::<dyn Fn(u32, u32) -> u32>::new(move |slot: u32, env: u32| {
            let (exports, start, saved) = {
                let st = s.borrow();
                (st.exports.clone(), st.calls.len(), st.saved_log_args.len())
            };
            let Some(exports) = exports else {
                wasm_bindgen::throw_str("the mod has no exports")
            };
            let Some(call) = Reflect::get(&exports, &"oxeon_call".into())
                .ok()
                .and_then(|f| f.dyn_into::<Function>().ok())
            else {
                wasm_bindgen::throw_str("the mod has no `oxeon_call`")
            };
            // (No borrow of the state while the mod runs: its host calls
            // borrow it.)
            let Err(e) = call.call2(&JsValue::NULL, &slot.into(), &env.into()) else {
                return 1;
            };
            let fuel_left = Reflect::get(&exports, &FUEL_GLOBAL.into())
                .ok()
                .and_then(|g| g.dyn_into::<WebAssembly::Global>().ok())
                .and_then(|g| i64::try_from(g.value()).ok());
            let unwinding = Reflect::get(&exports, &crate::UNWINDING_GLOBAL.into())
                .ok()
                .and_then(|g| g.dyn_into::<WebAssembly::Global>().ok())
                .and_then(|g| g.value().as_f64())
                == Some(1.0);
            if !crate::catchable(
                panic_trap(&message(&e)),
                fuel_left.is_some_and(|f| f < 0),
                unwinding,
                &s.borrow().calls[start..],
            ) {
                wasm_bindgen::throw_val(e);
            }
            // The drops in the closure's frames that are still to run (a
            // trap's: a panic ran them already).
            if let Some(unwind) = Reflect::get(&exports, &crate::UNWIND_EXPORT.into())
                .ok()
                .and_then(|f| f.dyn_into::<Function>().ok())
                && let Err(e) = unwind.call0(&JsValue::NULL)
            {
                wasm_bindgen::throw_val(e);
            }
            let mut st = s.borrow_mut();
            st.log_args.clear();
            st.saved_log_args.truncate(saved);
            let HostState {
                calls, log_sink, ..
            } = &mut *st;
            let caught = crate::Caught::take(calls, start, log_sink, &message(&e));
            st.caught = Some(caught);
            0
        })
        .into_js_value(),
    );
    let s = state.clone();
    add(
        "exit",
        Closure::<dyn FnMut(i32)>::new(move |code: i32| {
            s.borrow_mut().calls.push(HostCall::Exit { code });
        })
        .into_js_value(),
    );
    let s = state.clone();
    add(
        "abort",
        Closure::<dyn FnMut()>::new(move || {
            s.borrow_mut().calls.push(HostCall::Abort);
        })
        .into_js_value(),
    );
    let s = state.clone();
    add(
        "out_of_memory",
        Closure::<dyn FnMut(u32)>::new(move |bytes| {
            s.borrow_mut().calls.push(HostCall::OutOfMemory { bytes });
        })
        .into_js_value(),
    );
    // `oxeon.wait`: with one thread, nothing else could change the value,
    // so a wait without a limit is a deadlock; a browser can't block, so
    // a wait with one ends at once, as if its time ran out.
    let s = state.clone();
    add(
        "wait",
        Closure::<dyn FnMut(u32, u32, i64) -> u32>::new(
            move |addr: u32, expected: u32, timeout: i64| {
                let word = s.borrow_mut().copy_out(addr, 4);
                let Some(word) = word else {
                    wasm_bindgen::throw_str("a wait outside the memory");
                };
                if u32::from_le_bytes([word[0], word[1], word[2], word[3]]) != expected {
                    return 1;
                }
                if timeout < 0 {
                    s.borrow_mut().error = Some(crate::DEADLOCK.to_owned());
                    wasm_bindgen::throw_str(crate::DEADLOCK);
                }
                2
            },
        )
        .into_js_value(),
    );
    add(
        "notify",
        Closure::<dyn FnMut(u32, u32) -> u32>::new(|_addr: u32, _count: u32| 0).into_js_value(),
    );
    let s = state.clone();
    add(
        "despawn",
        Closure::<dyn FnMut(u64)>::new(move |entity| {
            let mut state = s.borrow_mut();
            if state.record(0) {
                state.calls.push(HostCall::Despawn(entity));
            }
        })
        .into_js_value(),
    );
    let s = state.clone();
    add(
        "observe",
        Closure::<dyn FnMut(u64, u32, u32, u32)>::new(move |entity, observer, ptr, len| {
            let mut state = s.borrow_mut();
            if !state.record(len as usize) {
                return;
            }
            if let Some(captures) = state.copy_out(ptr, len) {
                state.calls.push(HostCall::Observe {
                    entity,
                    observer,
                    captures,
                    relocs: Vec::new(),
                    arcs: Vec::new(),
                });
            }
        })
        .into_js_value(),
    );
    let imports = Object::new();
    Reflect::set(&imports, &"oxeon".into(), &oxeon).expect("setting a property on a new object");
    (imports, closures)
}

/// The mod's memory, for one call of a game's method: checked ranges,
/// and how many bytes were read (charged as fuel after the call).
struct MethodMemory {
    memory: WebAssembly::Memory,
    read: usize,
}

impl oxeon_host::Memory for MethodMemory {
    fn read(&mut self, addr: u32, len: u32) -> Option<Vec<u8>> {
        let end = addr.checked_add(len)?;
        if end > byte_len(&self.memory) {
            return None;
        }
        let mut bytes = vec![0; len as usize];
        Uint8Array::new(&self.memory.buffer())
            .subarray(addr, end)
            .copy_to(&mut bytes);
        self.read = self.read.saturating_add(bytes.len());
        Some(bytes)
    }
    fn write(&mut self, addr: u32, bytes: &[u8]) -> bool {
        let Some(end) = u32::try_from(bytes.len())
            .ok()
            .and_then(|n| addr.checked_add(n))
        else {
            return false;
        };
        if end > byte_len(&self.memory) {
            return false;
        }
        Uint8Array::new(&self.memory.buffer())
            .subarray(addr, end)
            .copy_from(bytes);
        true
    }
}

fn byte_len(memory: &WebAssembly::Memory) -> u32 {
    memory
        .buffer()
        .unchecked_into::<js_sys::ArrayBuffer>()
        .byte_length()
}

fn to_js(v: Value) -> JsValue {
    match v {
        Value::I32(v) => JsValue::from(v),
        Value::I64(v) => JsValue::from(v),
        Value::F32(v) => JsValue::from(v),
        Value::F64(v) => JsValue::from(v),
    }
}

fn from_js(v: &JsValue, kind: ValueKind) -> Option<Value> {
    Some(match kind {
        ValueKind::I32 => Value::I32(v.as_f64()? as i32),
        ValueKind::I64 => Value::I64(i64::try_from(v.clone()).ok()?),
        ValueKind::F32 => Value::F32(v.as_f64()? as f32),
        ValueKind::F64 => Value::F64(v.as_f64()?),
    })
}

/// A JavaScript error's message.
fn message(e: &JsValue) -> String {
    Reflect::get(e, &"message".into())
        .ok()
        .and_then(|m| m.as_string())
        .or_else(|| e.as_string())
        .unwrap_or_else(|| format!("{e:?}"))
}

/// Whether a trap (the engine's message) is one Rust panics on: a panic
/// (`unreachable` after the `panic` call), dividing by zero, an
/// overflowing division.
fn panic_trap(message: &str) -> bool {
    let text = message.to_lowercase();
    [
        "unreachable",
        "divide by zero",
        "division by zero",
        "remainder by zero",
        "integer overflow",
        "unrepresentable",
    ]
    .iter()
    .any(|m| text.contains(m))
}

/// What the browser can't give a program that imports it (`os`, as
/// [`ModuleInfo`] lists it), checked after its grants.
fn browser_refusals(os: &[String]) -> Result<(), RuntimeError> {
    for name in os {
        // What the browser gives (`oxeon_host`'s table): its WASI shim, and
        // standard input, which is empty here.
        if oxeon_host::find_os(name).is_some_and(|i| i.web) {
            continue;
        }
        let (what, import) = match name.split_once('/') {
            Some((module, f)) if oxeon_host::extension_of(module).is_some() => {
                ("a host extension", format!("{module}.{f}"))
            }
            Some((crate::NET_MODULE, f)) => ("`std::net`", format!("{}.{f}", crate::NET_MODULE)),
            Some((crate::PROCESS_MODULE, f)) => (
                "`std::process` (`Command`, `id`)",
                format!("{}.{f}", crate::PROCESS_MODULE),
            ),
            Some((crate::TERM_MODULE, f)) => (
                "the terminal (`crossterm::terminal`)",
                format!("{}.{f}", crate::TERM_MODULE),
            ),
            Some((module, f)) => ("`std::thread`", format!("{module}.{f}")),
            None => (
                "part of the operating system",
                format!("{}.{name}", crate::WASI_MODULE),
            ),
        };
        return Err(RuntimeError::Denied(format!(
            "the program uses {what} (`{import}`), which the browser can't give it; \
             run it with `oxeon run` instead"
        )));
    }
    Ok(())
}

/// A module's memory, for [`BrowserOs`].
struct JsMemory<'a>(&'a WebAssembly::Memory);

impl Memory for JsMemory<'_> {
    fn read(&self, ptr: u32, len: u32) -> Option<Vec<u8>> {
        let end = ptr.checked_add(len)?;
        if end > byte_len(self.0) {
            return None;
        }
        let mut bytes = vec![0; len as usize];
        Uint8Array::new(&self.0.buffer())
            .subarray(ptr, end)
            .copy_to(&mut bytes);
        Some(bytes)
    }

    fn write(&mut self, ptr: u32, bytes: &[u8]) -> bool {
        let Some(end) = ptr.checked_add(bytes.len() as u32) else {
            return false;
        };
        if end > byte_len(self.0) {
            return false;
        }
        Uint8Array::new(&self.0.buffer())
            .subarray(ptr, end)
            .copy_from(bytes);
        true
    }
}

/// Runs `f` with the program's operating system and memory: WASI's
/// `EBADF` if it has neither (a mod; it's refused before this).
fn with_os(
    s: &Rc<RefCell<HostState>>,
    f: impl FnOnce(&mut BrowserOs, &mut JsMemory<'_>, &mut dyn FnMut(u32, &[u8])) -> i32,
) -> i32 {
    let mut state = s.borrow_mut();
    let state = &mut *state;
    let (Some(os), Some(memory)) = (state.os.as_mut(), state.memory.clone()) else {
        return crate::browser_os::errno::BADF;
    };
    let sink = &mut state.output_sink;
    let console = &mut state.console;
    let mut out = |fd: u32, bytes: &[u8]| match sink {
        Some(sink) => sink(fd, bytes),
        None => {
            let buf = &mut console[if fd == 2 { 1 } else { 0 }];
            buf.extend_from_slice(bytes);
        }
    };
    let errno = f(os, &mut JsMemory(&memory), &mut out);
    flush_console(state, false);
    errno
}

/// Sends the console's whole lines (all of it, when the call has
/// `ended`) to `console.log` and `console.error`.
fn flush_console(state: &mut HostState, ended: bool) {
    for (i, buf) in state.console.iter_mut().enumerate() {
        let upto = if ended {
            buf.len()
        } else {
            buf.iter().rposition(|b| *b == b'\n').map_or(0, |n| n + 1)
        };
        if upto == 0 {
            continue;
        }
        let text: Vec<u8> = buf.drain(..upto).collect();
        let text = String::from_utf8_lossy(&text);
        for line in text.strip_suffix('\n').unwrap_or(&text).split('\n') {
            let line = JsValue::from(line);
            if i == 0 {
                web_sys_console(&line, false);
            } else {
                web_sys_console(&line, true);
            }
        }
    }
}

/// `console.log(line)` or `console.error(line)`, where there's a console.
fn web_sys_console(line: &JsValue, error: bool) {
    let Ok(console) = Reflect::get(&js_sys::global(), &"console".into()) else {
        return;
    };
    let name = if error { "error" } else { "log" };
    if let Ok(f) = Reflect::get(&console, &name.into())
        && let Ok(f) = f.dyn_into::<Function>()
    {
        let _ = f.call1(&console, line);
    }
}

/// The time on WASI's clock `id`, in nanoseconds: the realtime clock (0)
/// from `Date.now()`, the others from `performance.now()`, which never
/// goes back.
fn clock_now(id: u32) -> u64 {
    let ms = if id == 0 {
        js_sys::Date::now()
    } else {
        Reflect::get(&js_sys::global(), &"performance".into())
            .ok()
            .and_then(|p| {
                let now: Function = Reflect::get(&p, &"now".into()).ok()?.dyn_into().ok()?;
                now.call0(&p).ok()?.as_f64()
            })
            .unwrap_or_else(js_sys::Date::now)
    };
    (ms * 1_000_000.0) as u64
}

/// The `wasi_snapshot_preview1` module a program imports, over its
/// [`BrowserOs`]. (`std::thread::sleep` waits by looking at the clock:
/// programs run in a worker, where nothing else waits on it.)
fn wasi_functions(
    state: &Rc<RefCell<HostState>>,
    closures: &mut Vec<JsValue>,
) -> Result<Object, RuntimeError> {
    let wasi = Object::new();
    let mut add = |name: &str, f: JsValue| {
        Reflect::set(&wasi, &name.into(), &f).expect("setting a property on a new object");
        closures.push(f);
    };
    let s = state.clone();
    add(
        "args_sizes_get",
        Closure::<dyn FnMut(u32, u32) -> i32>::new(move |count, size| {
            with_os(&s, |os, mem, _| os.args_sizes_get(mem, count, size))
        })
        .into_js_value(),
    );
    let s = state.clone();
    add(
        "args_get",
        Closure::<dyn FnMut(u32, u32) -> i32>::new(move |ptrs, buf| {
            with_os(&s, |os, mem, _| os.args_get(mem, ptrs, buf))
        })
        .into_js_value(),
    );
    let s = state.clone();
    add(
        "environ_sizes_get",
        Closure::<dyn FnMut(u32, u32) -> i32>::new(move |count, size| {
            with_os(&s, |os, mem, _| os.environ_sizes_get(mem, count, size))
        })
        .into_js_value(),
    );
    let s = state.clone();
    add(
        "environ_get",
        Closure::<dyn FnMut(u32, u32) -> i32>::new(move |ptrs, buf| {
            with_os(&s, |os, mem, _| os.environ_get(mem, ptrs, buf))
        })
        .into_js_value(),
    );
    let s = state.clone();
    add(
        "fd_write",
        Closure::<dyn FnMut(u32, u32, u32, u32) -> i32>::new(move |fd, iovs, len, written| {
            with_os(&s, |os, mem, out| {
                os.fd_write(mem, fd, iovs, len, written, out)
            })
        })
        .into_js_value(),
    );
    let s = state.clone();
    add(
        "fd_read",
        Closure::<dyn FnMut(u32, u32, u32, u32) -> i32>::new(move |fd, iovs, len, read| {
            with_os(&s, |os, mem, _| os.fd_read(mem, fd, iovs, len, read))
        })
        .into_js_value(),
    );
    let s = state.clone();
    add(
        "fd_close",
        Closure::<dyn FnMut(u32) -> i32>::new(move |fd| with_os(&s, |os, _, _| os.fd_close(fd)))
            .into_js_value(),
    );
    let s = state.clone();
    add(
        "fd_fdstat_get",
        Closure::<dyn FnMut(u32, u32) -> i32>::new(move |fd, buf| {
            with_os(&s, |os, mem, _| os.fd_fdstat_get(mem, fd, buf))
        })
        .into_js_value(),
    );
    let s = state.clone();
    add(
        "clock_time_get",
        Closure::<dyn FnMut(u32, u64, u32) -> i32>::new(move |id, _precision, time| {
            with_os(&s, |_, mem, _| {
                if mem.write(time, &clock_now(id).to_le_bytes()) {
                    crate::browser_os::errno::SUCCESS
                } else {
                    crate::browser_os::errno::FAULT
                }
            })
        })
        .into_js_value(),
    );
    add(
        "sched_yield",
        Closure::<dyn FnMut() -> i32>::new(|| 0).into_js_value(),
    );
    let s = state.clone();
    add(
        "poll_oneoff",
        Closure::<dyn FnMut(u32, u32, u32, u32) -> i32>::new(
            move |subs, events, count, written| {
                with_os(&s, |os, mem, _| {
                    os.poll_oneoff(
                        mem,
                        subs,
                        events,
                        count,
                        written,
                        &mut clock_now,
                        &mut |id, at| {
                            while clock_now(id) < at {}
                        },
                    )
                })
            },
        )
        .into_js_value(),
    );
    let s = state.clone();
    add(
        "fd_prestat_get",
        Closure::<dyn FnMut(u32, u32) -> i32>::new(move |fd, buf| {
            with_os(&s, |os, mem, _| os.fd_prestat_get(mem, fd, buf))
        })
        .into_js_value(),
    );
    let s = state.clone();
    add(
        "fd_prestat_dir_name",
        Closure::<dyn FnMut(u32, u32, u32) -> i32>::new(move |fd, ptr, len| {
            with_os(&s, |os, mem, _| os.fd_prestat_dir_name(mem, fd, ptr, len))
        })
        .into_js_value(),
    );
    // Nine arguments: through a module that drops one (see
    // `PATH_OPEN_ADAPTER`).
    let s = state.clone();
    let open = Closure::<dyn FnMut(u32, u32, u32, u32, u32, u64, u32, u32) -> i32>::new(
        move |dirfd, _dirflags, ptr, len, oflags, rights, fdflags, out| {
            with_os(&s, |os, mem, _| {
                os.path_open(mem, dirfd, ptr, len, oflags, rights, fdflags, out)
            })
        },
    )
    .into_js_value();
    let adapter_imports = Object::new();
    let h = Object::new();
    Reflect::set(&h, &"f".into(), &open).expect("setting a property on a new object");
    Reflect::set(&adapter_imports, &"h".into(), &h).expect("setting a property on a new object");
    let adapter =
        WebAssembly::Module::new(&Uint8Array::from(crate::browser_os::PATH_OPEN_ADAPTER).into())
            .and_then(|m| WebAssembly::Instance::new(&m, &adapter_imports))
            .map_err(|e| RuntimeError::Instantiate(message(&e)))?;
    let path_open = Reflect::get(&adapter.exports(), &"f".into())
        .map_err(|e| RuntimeError::Instantiate(message(&e)))?;
    add("path_open", path_open);
    let s = state.clone();
    add(
        "fd_readdir",
        Closure::<dyn FnMut(u32, u32, u32, u64, u32) -> i32>::new(
            move |fd, buf, len, cookie, used| {
                with_os(&s, |os, mem, _| {
                    os.fd_readdir(mem, fd, buf, len, cookie, used)
                })
            },
        )
        .into_js_value(),
    );
    let s = state.clone();
    add(
        "path_create_directory",
        Closure::<dyn FnMut(u32, u32, u32) -> i32>::new(move |dirfd, ptr, len| {
            with_os(&s, |os, mem, _| {
                os.path_create_directory(mem, dirfd, ptr, len)
            })
        })
        .into_js_value(),
    );
    let s = state.clone();
    add(
        "path_remove_directory",
        Closure::<dyn FnMut(u32, u32, u32) -> i32>::new(move |dirfd, ptr, len| {
            with_os(&s, |os, mem, _| {
                os.path_remove_directory(mem, dirfd, ptr, len)
            })
        })
        .into_js_value(),
    );
    let s = state.clone();
    add(
        "path_unlink_file",
        Closure::<dyn FnMut(u32, u32, u32) -> i32>::new(move |dirfd, ptr, len| {
            with_os(&s, |os, mem, _| os.path_unlink_file(mem, dirfd, ptr, len))
        })
        .into_js_value(),
    );
    let s = state.clone();
    add(
        "path_rename",
        Closure::<dyn FnMut(u32, u32, u32, u32, u32, u32) -> i32>::new(
            move |from_fd, from_ptr, from_len, to_fd, to_ptr, to_len| {
                with_os(&s, |os, mem, _| {
                    os.path_rename(mem, from_fd, from_ptr, from_len, to_fd, to_ptr, to_len)
                })
            },
        )
        .into_js_value(),
    );
    let s = state.clone();
    add(
        "path_filestat_get",
        Closure::<dyn FnMut(u32, u32, u32, u32, u32) -> i32>::new(
            move |dirfd, _flags, ptr, len, buf| {
                with_os(&s, |os, mem, _| {
                    os.path_filestat_get(mem, dirfd, ptr, len, buf)
                })
            },
        )
        .into_js_value(),
    );
    // (The closure the adapter calls lives as long as the instance too.)
    closures.push(open);
    Ok(wasi)
}

#[cfg(test)]
mod tests {
    use super::*;
    use wasm_bindgen_test::wasm_bindgen_test as test;

    /// The browser's WASI shim gives exactly the WASI functions
    /// `oxeon_host`'s table marks as given in the browser (`web`).
    #[test]
    fn the_shim_gives_what_the_table_says() {
        let state = Rc::new(RefCell::new(HostState::default()));
        let mut closures = Vec::new();
        let wasi = wasi_functions(&state, &mut closures).unwrap();
        let mut given: Vec<String> = Object::keys(&wasi)
            .iter()
            .filter_map(|k| k.as_string())
            .collect();
        given.sort();
        let mut want: Vec<String> = oxeon_host::IMPORTS
            .iter()
            .filter(|i| i.module == oxeon_host::Module::Wasi && i.web)
            .map(|i| i.name.to_owned())
            .collect();
        want.sort();
        assert_eq!(given, want);
    }
}
