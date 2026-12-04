//! The native backend: Wasmtime, which compiles modules to machine code.

use wasmtime::{Caller, Config, Engine, Instance, Linker, Module, Store, Trap, Val, ValType};

use crate::{FUEL_GLOBAL, HostCall, PROVISIONAL, RuntimeConfig, RuntimeError, Value, ValueKind};

/// Wasmtime's own fuel, a backstop for modules without [`FUEL_GLOBAL`]:
/// this many times the budget, so a metered module's own count runs out
/// first. Wasmtime counts the charging instructions too (about ten), so a
/// loop whose body is one instruction costs it about eleven times as much.
const BACKSTOP: u64 = 16;

/// How often the clock behind [`RuntimeConfig::call_time_limit`] ticks.
const TICK: std::time::Duration = std::time::Duration::from_millis(10);

/// Shared compilation engine. Cheap to clone; create one per host.
#[derive(Clone)]
pub struct Runtime {
    engine: Engine,
    config: RuntimeConfig,
    /// The thread that advances the engine's epoch, with a time limit; it
    /// stops when the last clone of the runtime is dropped.
    _ticker: Option<std::sync::Arc<Ticker>>,
}

/// Stops the epoch thread when dropped.
struct Ticker(std::sync::Arc<std::sync::atomic::AtomicBool>);

impl Drop for Ticker {
    fn drop(&mut self) {
        self.0.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

/// Whether a trap is one Rust panics on: a panic (`unreachable` after the
/// `panic` call), dividing by zero, an overflowing division.
fn panic_trap(trap: &Trap) -> bool {
    matches!(
        trap,
        Trap::UnreachableCodeReached | Trap::IntegerDivisionByZero | Trap::IntegerOverflow
    )
}

/// The epoch ticks a call may run for: its limit, rounded up, and one more
/// since the first tick may come at once.
fn deadline_ticks(limit: std::time::Duration) -> u64 {
    (limit.as_nanos().div_ceil(TICK.as_nanos()) as u64).saturating_add(1)
}

/// The engine's settings for `config`: the same for compiling ahead of
/// time and for loading what was compiled, which Wasmtime checks.
fn engine_config(config: &RuntimeConfig) -> Config {
    let mut wasm_config = Config::new();
    wasm_config
        .consume_fuel(true)
        .epoch_interruption(config.call_time_limit.is_some())
        // Components' async calls, which the compiler's build of Wasmtime
        // supports and code compiled ahead of time would then need.
        .concurrency_support(false);
    // With the compiler come Wasmtime's garbage collection, exceptions and
    // threads, which code compiled ahead of time would then need, and a
    // runner without the compiler lacks. Oxeon's modules use none of them.
    #[cfg(feature = "compiler")]
    wasm_config
        .cranelift_nan_canonicalization(config.canonicalize_nans)
        .gc_support(false)
        .wasm_exceptions(false)
        .wasm_threads(false);
    wasm_config
}

impl Runtime {
    /// The settings it was made with.
    pub fn config(&self) -> &RuntimeConfig {
        &self.config
    }

    pub fn new(config: RuntimeConfig) -> Result<Self, RuntimeError> {
        let engine = Engine::new(&engine_config(&config))
            .map_err(|e| RuntimeError::Compile(e.to_string()))?;
        let ticker = config.call_time_limit.map(|_| {
            let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let (engine, stopped) = (engine.clone(), stop.clone());
            std::thread::Builder::new()
                .name("oxeon-epoch".to_owned())
                .spawn(move || {
                    while !stopped.load(std::sync::atomic::Ordering::Relaxed) {
                        std::thread::sleep(TICK);
                        engine.increment_epoch();
                    }
                })
                .expect("the epoch thread starts");
            std::sync::Arc::new(Ticker(stop))
        });
        Ok(Self {
            engine,
            config,
            _ticker: ticker,
        })
    }

    /// Compiles a WebAssembly binary (or WAT text) to native code.
    #[cfg(feature = "compiler")]
    pub fn load(&self, wasm: &[u8]) -> Result<LoadedModule, RuntimeError> {
        let module =
            Module::new(&self.engine, wasm).map_err(|e| RuntimeError::Compile(format!("{e:#}")))?;
        // A mod never reaches the operating system.
        self.checked(module, wasm, None)
    }

    /// Compiles a program, whose WASI imports are checked against `grants`
    /// (a mod's are refused: see [`Runtime::load`]).
    #[cfg(all(feature = "wasi", feature = "compiler"))]
    pub fn load_program(
        &self,
        wasm: &[u8],
        grants: &crate::OsGrants,
    ) -> Result<LoadedModule, RuntimeError> {
        let module =
            Module::new(&self.engine, wasm).map_err(|e| RuntimeError::Compile(format!("{e:#}")))?;
        self.checked(module, wasm, Some(grants))
    }

    /// A program's native code, compiled ahead of time for
    /// [`Runtime::load_program_precompiled`] with this runtime's settings.
    /// It's compiled for the host's platform without its CPU's own
    /// features, so it runs on any machine of the same platform.
    #[cfg(feature = "compiler")]
    pub fn precompile(&self, wasm: &[u8]) -> Result<Vec<u8>, RuntimeError> {
        let mut config = engine_config(&self.config);
        config
            .target(&target_lexicon::HOST.to_string())
            .map_err(|e| RuntimeError::Compile(format!("{e:#}")))?;
        let engine = Engine::new(&config).map_err(|e| RuntimeError::Compile(format!("{e:#}")))?;
        engine
            .precompile_module(wasm)
            .map_err(|e| RuntimeError::Compile(format!("{e:#}")))
    }

    /// A program from the native code [`Runtime::precompile`] made of
    /// `wasm`, checked as [`Runtime::load_program`] checks it. Fails if the
    /// code was made by another version of Wasmtime, with other settings,
    /// or for another platform.
    ///
    /// The code is run as it is: it must come from as trusted a place as
    /// this program itself (a built executable's own file).
    #[cfg(feature = "wasi")]
    pub fn load_program_precompiled(
        &self,
        code: &[u8],
        wasm: &[u8],
        grants: &crate::OsGrants,
    ) -> Result<LoadedModule, RuntimeError> {
        // SAFETY: `code` is what `precompile` wrote into the executable
        // being run, which is native code the user already runs; Wasmtime
        // checks its version, settings and platform before using it.
        let module = unsafe { Module::deserialize(&self.engine, code) }
            .map_err(|e| RuntimeError::Compile(format!("{e:#}")))?;
        self.checked(module, wasm, Some(grants))
    }

    /// `module` (made from `wasm`), once its imports are checked: the
    /// capabilities it uses, and the operating system only as `grants`
    /// allow (never, for a mod). Every way of loading goes through here.
    fn checked(
        &self,
        module: Module,
        wasm: &[u8],
        grants: Option<&crate::OsGrants>,
    ) -> Result<LoadedModule, RuntimeError> {
        self.config.capabilities.check(
            module
                .imports()
                .filter(|i| i.module() == "oxeon")
                .map(|i| i.name()),
        )?;
        let os: Vec<String> = module
            .imports()
            .filter_map(|i| match i.module() {
                crate::WASI_MODULE => Some(i.name().to_owned()),
                crate::NET_MODULE => Some(format!("{}/{}", crate::NET_MODULE, i.name())),
                _ => None,
            })
            .collect();
        crate::check_wasi(os.iter().map(String::as_str), grants)?;
        Ok(LoadedModule {
            module,
            format_sites: std::sync::Arc::new(crate::format_sites(wasm)),
        })
    }

    /// An instance of a program, reaching the operating system as `grants`
    /// allow: its arguments and the variables listed, its input if
    /// granted, its output, and the directories mapped in.
    #[cfg(feature = "wasi")]
    pub fn instantiate_program(
        &self,
        module: &LoadedModule,
        grants: &crate::OsGrants,
    ) -> Result<ModInstance, RuntimeError> {
        let mut wasi = wasmtime_wasi::WasiCtxBuilder::new();
        wasi.args(&grants.args)
            .envs(&grants.env)
            .inherit_stdout()
            .inherit_stderr();
        if grants.stdin {
            wasi.inherit_stdin();
        }
        // A directory granted for reading and for writing is mapped once,
        // for both (twice, the program would find the read-only one).
        let mut dirs: Vec<crate::DirGrant> = Vec::new();
        for dir in &grants.dirs {
            match dirs.iter_mut().find(|d| d.guest == dir.guest) {
                Some(d) => d.write |= dir.write,
                None => dirs.push(dir.clone()),
            }
        }
        for dir in &dirs {
            let perms = if dir.write {
                wasmtime_wasi::FsPerms::ReadWrite
            } else {
                wasmtime_wasi::FsPerms::ReadOnly
            };
            wasi.preopened_dir(&dir.host, &dir.guest, perms)
                .map_err(|e| {
                    RuntimeError::Instantiate(format!(
                        "could not open the directory `{}`: {e}",
                        dir.host.display()
                    ))
                })?;
        }
        let mut instance = self.instantiate_with(module, Some(wasi.build_p1()))?;
        instance.store.data_mut().net.connect = grants.connect.clone();
        instance.store.data_mut().net.listen = grants.listen.clone();
        Ok(instance)
    }

    /// Creates an isolated instance with its own memory and fuel budget.
    pub fn instantiate(&self, module: &LoadedModule) -> Result<ModInstance, RuntimeError> {
        self.instantiate_with(module, None)
    }

    #[cfg(not(feature = "wasi"))]
    fn instantiate_with(
        &self,
        module: &LoadedModule,
        _wasi: Option<()>,
    ) -> Result<ModInstance, RuntimeError> {
        self.instantiate_inner(module)
    }

    #[cfg(feature = "wasi")]
    fn instantiate_with(
        &self,
        module: &LoadedModule,
        wasi: Option<wasmtime_wasi::p1::WasiP1Ctx>,
    ) -> Result<ModInstance, RuntimeError> {
        let program = wasi.is_some();
        self.instantiate_inner(module, wasi, program)
    }

    fn instantiate_inner(
        &self,
        module: &LoadedModule,
        #[cfg(feature = "wasi")] wasi: Option<wasmtime_wasi::p1::WasiP1Ctx>,
        #[cfg(feature = "wasi")] program: bool,
    ) -> Result<ModInstance, RuntimeError> {
        let state = HostState {
            #[cfg(feature = "wasi")]
            wasi,
            limits: wasmtime::StoreLimitsBuilder::new()
                .memory_size(self.config.max_memory_bytes)
                // Growing past the limit fails (`memory.grow` gives -1), as
                // in WebAssembly: Oxeon's allocator then tells the host
                // (`out_of_memory`) before it traps.
                .trap_on_grow_failure(false)
                .build(),
            rng: Some(crate::Rng::new(self.config.random_seed)),
            format_sites: module.format_sites.clone(),
            recorded: crate::Recorded::new(&self.config),
            ..HostState::default()
        };
        let mut store = Store::new(&self.engine, state);
        store.limiter(|state| &mut state.limits);
        if let Some(limit) = self.config.call_time_limit {
            // Setting up its memory runs code too.
            store.set_epoch_deadline(deadline_ticks(limit));
        }
        // Before instantiating: setting up memory can use fuel (on some
        // platforms, data segments are copied by compiled code).
        store
            .set_fuel(self.config.fuel_per_instance.saturating_mul(BACKSTOP))
            .map_err(|e| RuntimeError::Instantiate(e.to_string()))?;
        #[allow(unused_mut)]
        let mut linker =
            host_functions(&self.engine).map_err(|e| RuntimeError::Instantiate(e.to_string()))?;
        // Only a program's instance links WASI.
        #[cfg(feature = "wasi")]
        if program {
            wasmtime_wasi::p1::add_to_linker_sync(&mut linker, |s: &mut HostState| {
                s.wasi.as_mut().expect("a program's instance has WASI")
            })
            .map_err(|e| RuntimeError::Instantiate(e.to_string()))?;
            // Wasmtime's waits on a timer that ticks each millisecond: a
            // 1 ms sleep took 2 ms. This one sleeps the thread.
            linker.allow_shadowing(true);
            linker
                .func_wrap("wasi_snapshot_preview1", "poll_oneoff", poll_oneoff)
                .map_err(|e| RuntimeError::Instantiate(e.to_string()))?;
            linker.allow_shadowing(false);
            crate::net::add_to_linker(&mut linker)
                .map_err(|e| RuntimeError::Instantiate(e.to_string()))?;
        }
        let instance = linker
            .instantiate(&mut store, &module.module)
            .map_err(|e| RuntimeError::Instantiate(e.to_string()))?;
        let mut instance = ModInstance {
            store,
            instance,
            fuel: self.config.fuel_per_instance,
            time_limit: self.config.call_time_limit,
        };
        instance.refuel()?;
        Ok(instance)
    }
}

/// WASI's `poll_oneoff` for clocks (what `std::thread::sleep` uses):
/// waits for the soonest of the `count` subscriptions at `subs`, by
/// sleeping the thread, and writes an event at `events` for each that's
/// due, and their number at `written`. Each clock's time is relative, or,
/// for the wall clock, absolute. Waiting on files isn't supported
/// (`ENOTSUP`).
#[cfg(feature = "wasi")]
fn poll_oneoff(
    mut caller: Caller<'_, HostState>,
    subs: i32,
    events: i32,
    count: i32,
    written: i32,
) -> i32 {
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
    const EFAULT: i32 = 21;
    const EINVAL: i32 = 28;
    const ENOTSUP: i32 = 58;
    let Some(memory) = caller
        .get_export("memory")
        .and_then(wasmtime::Extern::into_memory)
    else {
        return EFAULT;
    };
    let count = count as u32 as usize;
    if count == 0 || count > 1024 {
        return EINVAL;
    }
    let mut table = vec![0u8; count * 48];
    if memory
        .read(&caller, subs as u32 as usize, &mut table)
        .is_err()
    {
        return EFAULT;
    }
    let start = Instant::now();
    let u64_at =
        |s: &[u8], at: usize| u64::from_le_bytes(s[at..at + 8].try_into().expect("8 bytes"));
    // Each subscription's user data and when it's due.
    let mut due = Vec::with_capacity(count);
    for sub in table.as_chunks::<48>().0 {
        // Tag 0: a clock. 1 and 2 wait on files.
        if sub[8] != 0 {
            return ENOTSUP;
        }
        let clock = u32::from_le_bytes(sub[16..20].try_into().expect("4 bytes"));
        let timeout = u64_at(sub, 24);
        let absolute = sub[40] & 1 != 0;
        let wait = match (clock, absolute) {
            (0..=3, false) => Duration::from_nanos(timeout),
            // The wall clock's time.
            (0, true) => {
                let now = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default();
                Duration::from_nanos(timeout).saturating_sub(now)
            }
            _ => return EINVAL,
        };
        due.push((u64_at(sub, 0), start + wait));
    }
    let soonest = due.iter().map(|d| d.1).min().expect("a subscription");
    let now = Instant::now();
    if soonest > now {
        std::thread::sleep(soonest - now);
    }
    // An event for each subscription that's due: its user data, no error,
    // and the type 0 (a clock).
    let now = Instant::now();
    let mut out = Vec::new();
    for (data, when) in &due {
        if *when <= now {
            let mut event = [0u8; 32];
            event[..8].copy_from_slice(&data.to_le_bytes());
            out.extend_from_slice(&event);
        }
    }
    let n = (out.len() / 32) as u32;
    if memory
        .write(&mut caller, events as u32 as usize, &out)
        .is_err()
        || memory
            .write(&mut caller, written as u32 as usize, &n.to_le_bytes())
            .is_err()
    {
        return EFAULT;
    }
    0
}

pub struct LoadedModule {
    module: Module,
    /// The messages its `format!` calls fill in.
    format_sites: std::sync::Arc<Vec<Vec<oxeon_syntax::format::Piece>>>,
}

pub struct ModInstance {
    store: Store<HostState>,
    instance: Instance,
    /// The fuel budget [`ModInstance::refuel`] restores.
    fuel: u64,
    time_limit: Option<std::time::Duration>,
}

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
        let func = self
            .instance
            .get_func(&mut self.store, name)
            .ok_or_else(|| RuntimeError::MissingExport(name.to_owned()))?;
        let ty = func.ty(&self.store);
        let params: Vec<ValType> = ty.params().collect();
        let matches = params.len() == args.len()
            && params
                .iter()
                .zip(args)
                .all(|(p, a)| Some(a.kind()) == kind_of(p));
        if !matches {
            return Err(RuntimeError::MissingExport(name.to_owned()));
        }
        let args: Vec<Val> = args.iter().map(|a| to_val(*a)).collect();
        let mut results: Vec<Val> = ty.results().map(|_| Val::I32(0)).collect();
        if let Some(limit) = self.time_limit {
            self.store.set_epoch_deadline(deadline_ticks(limit));
        }
        let stack = self.global_i32(crate::STACK_GLOBAL);
        if let Err(e) = func.call(&mut self.store, &args, &mut results) {
            // A trap leaves the stack where it was: back to where the call
            // started, for the next call.
            let overflowed = stack.is_some()
                && self
                    .global_i32(crate::STACK_GLOBAL)
                    .is_some_and(|sp| sp < 0);
            // A panic that nothing caught still runs the drops of the
            // frames it leaves (a trap Rust panics on, here: a panic ran
            // them already), as Rust unwinds out of `main`.
            let unwinding = self.global_i32(crate::UNWINDING_GLOBAL) == Some(1);
            let out_of_fuel = e.downcast_ref::<Trap>() == Some(&Trap::OutOfFuel)
                || self.global_i64(FUEL_GLOBAL).is_some_and(|f| f < 0);
            if !overflowed
                && crate::catchable(
                    e.downcast_ref::<Trap>().is_some_and(panic_trap),
                    out_of_fuel,
                    unwinding,
                    &self.store.data().calls,
                )
                && let Some(unwind) = self
                    .instance
                    .get_func(&mut self.store, crate::UNWIND_EXPORT)
            {
                let _ = unwind.call(&mut self.store, &[], &mut []);
            }
            self.set_global_i32(crate::UNWIND_GLOBAL, 0);
            self.set_global_i32(crate::UNWINDING_GLOBAL, 0);
            if let Some(sp) = stack {
                self.set_global_i32(crate::STACK_GLOBAL, sp);
            }
            if let (Some(limit), Some(Trap::Interrupt)) =
                (self.time_limit, e.downcast_ref::<Trap>())
            {
                return Err(RuntimeError::TimedOut(limit));
            }
            let out_of_fuel = e.downcast_ref::<Trap>() == Some(&Trap::OutOfFuel)
                || e.downcast_ref::<HostOutOfFuel>().is_some()
                || self.global_i64(FUEL_GLOBAL).is_some_and(|f| f < 0);
            let out_of_memory = HostCall::out_of_memory_in(&self.store.data().calls);
            if let Some(code) = HostCall::exit_in(&self.store.data().calls) {
                return Err(RuntimeError::Exit(code));
            }
            return Err(if out_of_fuel {
                RuntimeError::OutOfFuel
            } else if let Some(bytes) = out_of_memory {
                RuntimeError::OutOfMemory(bytes)
            } else if overflowed {
                RuntimeError::Trap(crate::STACK_OVERFLOW.to_owned())
            } else {
                // The trap itself, without Wasmtime's backtrace.
                let raw = match e.downcast_ref::<Trap>() {
                    Some(trap) => trap.to_string(),
                    None => e.root_cause().to_string(),
                };
                RuntimeError::Trap(crate::trap_message(&raw))
            });
        }
        Ok(results.iter().filter_map(from_val).collect())
    }

    /// The parameter kinds of an exported function.
    pub fn params(&mut self, name: &str) -> Option<Vec<ValueKind>> {
        let func = self.instance.get_func(&mut self.store, name)?;
        func.ty(&self.store).params().map(|p| kind_of(&p)).collect()
    }

    /// Restores the full fuel budget, e.g. before each system call, so one
    /// call can't use up the budget of the next.
    /// Whether the module keeps its memory from call to call (it has the
    /// free-list allocator, and exports it as [`crate::ALLOC_EXPORT`]): its
    /// heap mustn't be reset between calls.
    pub fn keeps_heap(&mut self) -> bool {
        self.instance
            .get_export(&mut self.store, crate::ALLOC_EXPORT)
            .and_then(|e| e.into_func())
            .is_some()
    }

    pub fn refuel(&mut self) -> Result<(), RuntimeError> {
        self.refuel_with(self.fuel)
    }

    /// Gives the next call `fuel` (at most the full budget).
    pub fn refuel_with(&mut self, fuel: u64) -> Result<(), RuntimeError> {
        let fuel = fuel.min(self.fuel);
        if let Some(global) = self.instance.get_global(&mut self.store, FUEL_GLOBAL) {
            global
                .set(&mut self.store, Val::I64(fuel.min(i64::MAX as u64) as i64))
                .map_err(|e| RuntimeError::Instantiate(e.to_string()))?;
        }
        self.store
            .set_fuel(fuel.saturating_mul(BACKSTOP))
            .map_err(|e| RuntimeError::Instantiate(e.to_string()))
    }

    /// The full budget [`ModInstance::refuel`] gives.
    pub fn fuel_budget(&self) -> u64 {
        self.fuel
    }

    fn memory(&mut self) -> Result<wasmtime::Memory, RuntimeError> {
        self.instance
            .get_memory(&mut self.store, "memory")
            .ok_or_else(|| RuntimeError::Memory("the module doesn't export `memory`".to_owned()))
    }

    /// Writes into the module's exported memory, growing it if needed.
    pub fn write_memory(&mut self, offset: usize, bytes: &[u8]) -> Result<(), RuntimeError> {
        let memory = self.memory()?;
        let needed = (offset + bytes.len()).div_ceil(65536) as u64;
        let have = memory.size(&self.store);
        if needed > have {
            memory
                .grow(&mut self.store, needed - have)
                .map_err(|e| RuntimeError::Memory(e.to_string()))?;
        }
        memory
            .write(&mut self.store, offset, bytes)
            .map_err(|e| RuntimeError::Memory(e.to_string()))
    }

    /// Reads from the module's exported memory.
    pub fn read_memory(&mut self, offset: usize, len: usize) -> Result<Vec<u8>, RuntimeError> {
        let memory = self.memory()?;
        let mut bytes = vec![0; len];
        memory
            .read(&self.store, offset, &mut bytes)
            .map_err(|e| RuntimeError::Memory(e.to_string()))?;
        Ok(bytes)
    }

    /// The host calls made since the last time, oldest first. Provisional
    /// entity ids start again from zero after this.
    pub fn take_host_calls(&mut self) -> Vec<HostCall> {
        let state = self.store.data_mut();
        state.next_provisional = 0;
        state.recorded.reset();
        state.log_args.clear();
        state.saved_log_args.clear();
        std::mem::take(&mut state.calls)
    }

    /// Sends logged messages to `sink` as they're logged (a terminal can show
    /// them while the call runs), instead of recording them as
    /// [`HostCall::Log`]s; `None` records them again. Panics are still
    /// recorded.
    pub fn set_log_sink(&mut self, sink: Option<crate::LogSink>) {
        self.store.data_mut().log_sink = sink;
    }

    /// Sets an exported mutable `i32` global; false if the module has none.
    pub fn set_global_i32(&mut self, name: &str, value: i32) -> bool {
        match self.instance.get_global(&mut self.store, name) {
            Some(global) => global.set(&mut self.store, Val::I32(value)).is_ok(),
            None => false,
        }
    }

    /// The value of an exported `i32` global, if the module has one.
    pub fn global_i32(&mut self, name: &str) -> Option<i32> {
        let global = self.instance.get_global(&mut self.store, name)?;
        global.get(&mut self.store).i32()
    }

    fn global_i64(&mut self, name: &str) -> Option<i64> {
        let global = self.instance.get_global(&mut self.store, name)?;
        global.get(&mut self.store).i64()
    }

    /// What's left of the call's budget.
    pub fn remaining_fuel(&mut self) -> u64 {
        match self.global_i64(FUEL_GLOBAL) {
            Some(f) => f.max(0) as u64,
            None => self.store.get_fuel().unwrap_or(0) / BACKSTOP,
        }
    }
}

/// Per-instance host state.
#[derive(Default)]
pub struct HostState {
    calls: Vec<HostCall>,
    next_provisional: u64,
    /// The arguments of the log message being sent.
    log_args: Vec<(u32, u64)>,
    /// Where logged messages go as they're logged, if not into `calls`.
    log_sink: Option<crate::LogSink>,
    /// Arguments set aside by `log_save` while a message formats a value
    /// with messages of its own (your `fmt`); `log_restore` brings them back.
    saved_log_args: Vec<Vec<(u32, u64)>>,
    rng: Option<crate::Rng>,
    limits: wasmtime::StoreLimits,
    format_sites: std::sync::Arc<Vec<Vec<oxeon_syntax::format::Piece>>>,
    /// The panic `catch` caught last: its site and arguments.
    caught: Option<crate::Caught>,
    /// Where each caught panic's message without arguments was written,
    /// in a module that keeps its memory.
    static_messages: std::collections::HashMap<String, u32>,
    /// A program's operating system, through WASI; a mod's is `None`.
    #[cfg(feature = "wasi")]
    wasi: Option<wasmtime_wasi::p1::WasiP1Ctx>,
    /// A program's connections, and where it may connect.
    #[cfg(feature = "wasi")]
    pub(crate) net: crate::net::NetState,
    /// What the call has recorded so far, against its limits.
    recorded: crate::Recorded,
}

/// A recorded call took the mod's fuel below zero.
#[derive(Debug)]
struct HostOutOfFuel;

impl std::fmt::Display for HostOutOfFuel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("out of fuel")
    }
}

impl std::error::Error for HostOutOfFuel {}

/// Counts a call that records something for the host and copies `bytes`
/// of the mod's memory, before anything is copied: it may not go over the
/// call's limits, and it costs fuel ([`crate::host_call_fuel`]), from the
/// module's own count or, for a module without one, Wasmtime's.
fn record(caller: &mut Caller<'_, HostState>, bytes: usize) -> wasmtime::Result<()> {
    caller
        .data_mut()
        .recorded
        .add(bytes)
        .map_err(wasmtime::Error::msg)?;
    let cost = crate::host_call_fuel(bytes);
    match caller.get_export(FUEL_GLOBAL).and_then(|e| e.into_global()) {
        Some(fuel) => {
            let left = fuel
                .get(&mut *caller)
                .i64()
                .unwrap_or(0)
                .saturating_sub(cost);
            fuel.set(&mut *caller, Val::I64(left))?;
            if left < 0 {
                return Err(wasmtime::Error::new(HostOutOfFuel));
            }
        }
        None => {
            let cost = (cost as u64).saturating_mul(BACKSTOP);
            let left = caller.get_fuel()?;
            caller.set_fuel(left.saturating_sub(cost))?;
            if left < cost {
                return Err(wasmtime::Error::new(HostOutOfFuel));
            }
        }
    }
    Ok(())
}

/// Puts `bytes` on the calling mod's heap (growing its memory if needed),
/// as `format!`'s text goes: returns their address.
fn write_heap(caller: &mut Caller<'_, HostState>, bytes: &[u8]) -> wasmtime::Result<u32> {
    // A module with the free-list allocator gives the block, so the text
    // can be freed with the rest.
    if let Some(alloc) = caller
        .get_export(crate::ALLOC_EXPORT)
        .and_then(|e| e.into_func())
    {
        let alloc = alloc.typed::<u32, u32>(&*caller)?;
        let ptr = alloc.call(&mut *caller, bytes.len() as u32)?;
        let memory = caller
            .get_export("memory")
            .and_then(|e| e.into_memory())
            .ok_or_else(|| wasmtime::Error::msg("the mod has no memory"))?;
        memory
            .data_mut(&mut *caller)
            .get_mut(ptr as usize..ptr as usize + bytes.len())
            .ok_or_else(|| wasmtime::Error::msg("a block outside the module's memory"))?
            .copy_from_slice(bytes);
        return Ok(ptr);
    }
    let heap = caller
        .get_export("oxeon_heap")
        .and_then(|e| e.into_global())
        .ok_or_else(|| wasmtime::Error::msg("the mod has no heap"))?;
    let memory = caller
        .get_export("memory")
        .and_then(|e| e.into_memory())
        .ok_or_else(|| wasmtime::Error::msg("the mod has no memory"))?;
    let top = heap.get(&mut *caller).i32().unwrap_or(0) as u32;
    let ptr = crate::format_address(top);
    let end = ptr as u64 + bytes.len() as u64;
    let size = memory.data_size(&*caller) as u64;
    if end > size {
        memory.grow(&mut *caller, (end - size).div_ceil(65536))?;
    }
    memory.data_mut(&mut *caller)[ptr as usize..end as usize].copy_from_slice(bytes);
    heap.set(&mut *caller, Val::I32(end as i32))?;
    Ok(ptr)
}

/// Copies `len` bytes at `ptr` out of the calling mod's memory.
fn copy_out(caller: &mut Caller<'_, HostState>, ptr: u32, len: u32) -> wasmtime::Result<Vec<u8>> {
    let memory = caller
        .get_export("memory")
        .and_then(|e| e.into_memory())
        .ok_or_else(|| wasmtime::Error::msg("the mod has no memory"))?;
    let (start, end) = (ptr as usize, ptr as usize + len as usize);
    Ok(memory
        .data(&*caller)
        .get(start..end)
        .ok_or_else(|| wasmtime::Error::msg("a value outside the mod's memory"))?
        .to_vec())
}

/// The `oxeon` module mods import from. Every function only records a
/// [`HostCall`], so the mod can't reach the game directly.
fn host_functions(engine: &Engine) -> wasmtime::Result<Linker<HostState>> {
    let mut linker = Linker::new(engine);
    linker.func_wrap(
        "oxeon",
        "spawn",
        |mut caller: Caller<'_, HostState>| -> wasmtime::Result<u64> {
            record(&mut caller, 0)?;
            let state = caller.data_mut();
            let id = PROVISIONAL | state.next_provisional;
            state.next_provisional += 1;
            state.calls.push(HostCall::Spawn(id));
            Ok(id)
        },
    )?;
    linker.func_wrap(
        "oxeon",
        "insert",
        |mut caller: Caller<'_, HostState>,
         entity: u64,
         component: u32,
         ptr: u32,
         len: u32|
         -> wasmtime::Result<()> {
            record(&mut caller, len as usize)?;
            // Copy now: the mod may reuse that memory before the call ends.
            let bytes = copy_out(&mut caller, ptr, len)?;
            caller.data_mut().calls.push(HostCall::Insert {
                entity,
                component,
                bytes,
            });
            Ok(())
        },
    )?;
    linker.func_wrap(
        "oxeon",
        "write",
        |mut caller: Caller<'_, HostState>, ty: u32, ptr: u32, len: u32| -> wasmtime::Result<()> {
            record(&mut caller, len as usize)?;
            let bytes = copy_out(&mut caller, ptr, len)?;
            caller.data_mut().calls.push(HostCall::Write { ty, bytes });
            Ok(())
        },
    )?;
    linker.func_wrap(
        "oxeon",
        "init_resource",
        |mut caller: Caller<'_, HostState>, ty: u32| -> wasmtime::Result<()> {
            record(&mut caller, 0)?;
            caller.data_mut().calls.push(HostCall::InitResource { ty });
            Ok(())
        },
    )?;
    linker.func_wrap(
        "oxeon",
        "insert_resource",
        |mut caller: Caller<'_, HostState>, ty: u32, ptr: u32, len: u32| -> wasmtime::Result<()> {
            record(&mut caller, len as usize)?;
            let bytes = copy_out(&mut caller, ptr, len)?;
            caller
                .data_mut()
                .calls
                .push(HostCall::InsertResource { ty, bytes });
            Ok(())
        },
    )?;
    linker.func_wrap(
        "oxeon",
        "random",
        |mut caller: Caller<'_, HostState>| -> u64 {
            caller
                .data_mut()
                .rng
                .get_or_insert_with(|| crate::Rng::new(None))
                .next()
        },
    )?;
    linker.func_wrap(
        "oxeon",
        "log_arg",
        |mut caller: Caller<'_, HostState>, kind: u32, bits: u64| {
            let text = crate::text_at(kind, bits)
                .and_then(|(ptr, len)| copy_out(&mut caller, ptr, len).ok());
            crate::push_log_arg(&mut caller.data_mut().log_args, kind, bits, text);
        },
    )?;
    // `format!`: the text goes on the mod's heap; returns its address and
    // length (`address | length << 32`).
    linker.func_wrap(
        "oxeon",
        "format",
        |mut caller: Caller<'_, HostState>, site: u32| -> wasmtime::Result<i64> {
            let args = std::mem::take(&mut caller.data_mut().log_args);
            let text = caller
                .data()
                .format_sites
                .get(site as usize)
                .map(|pieces| oxeon_syntax::format::render(pieces, &args))
                .unwrap_or_default();
            let ptr = write_heap(&mut caller, text.as_bytes())?;
            Ok((ptr as u64 | (text.len() as u64) << 32) as i64)
        },
    )?;
    // A caught panic's message, for its payload, on the heap.
    linker.func_wrap(
        "oxeon",
        "panic_message",
        |mut caller: Caller<'_, HostState>| -> wasmtime::Result<i64> {
            let state = caller.data_mut();
            let caught = state.caught.take();
            let (text, formatted) = crate::caught_message(&state.format_sites, caught);
            // A message without arguments is a `&'static str`, never
            // freed: in a module that keeps its memory (the free-list
            // allocator), each is written once, however often it's caught.
            let interned = !formatted && caller.get_export(crate::ALLOC_EXPORT).is_some();
            let ptr = match caller.data().static_messages.get(&text) {
                Some(&ptr) if interned => ptr,
                _ => {
                    let ptr = write_heap(&mut caller, text.as_bytes())?;
                    if interned {
                        caller.data_mut().static_messages.insert(text.clone(), ptr);
                    }
                    ptr
                }
            };
            Ok(crate::panic_message_bits(ptr, text.len(), formatted) as i64)
        },
    )?;
    linker.func_wrap("oxeon", "log_save", |mut caller: Caller<'_, HostState>| {
        let state = caller.data_mut();
        let args = std::mem::take(&mut state.log_args);
        state.saved_log_args.push(args);
    })?;
    linker.func_wrap(
        "oxeon",
        "log_restore",
        |mut caller: Caller<'_, HostState>| {
            let state = caller.data_mut();
            state.log_args = state.saved_log_args.pop().unwrap_or_default();
        },
    )?;
    linker.func_wrap(
        "oxeon",
        "log",
        |mut caller: Caller<'_, HostState>, site: u32| -> wasmtime::Result<()> {
            // Kept for the host to show after the call, unless it's shown
            // as it's logged.
            if caller.data().log_sink.is_none() {
                let bytes = caller.data().log_args.len() * size_of::<(u32, u64)>();
                record(&mut caller, bytes)?;
            }
            let state = caller.data_mut();
            let args = std::mem::take(&mut state.log_args);
            match &mut state.log_sink {
                Some(sink) => sink(site, &args),
                None => state.calls.push(HostCall::Log { site, args }),
            }
            Ok(())
        },
    )?;
    linker.func_wrap(
        "oxeon",
        "panic",
        |mut caller: Caller<'_, HostState>, site: u32| {
            let state = caller.data_mut();
            let args = std::mem::take(&mut state.log_args);
            state.calls.push(HostCall::Panic { site, args });
        },
    )?;
    linker.func_wrap(
        "oxeon",
        "catch",
        |mut caller: Caller<'_, HostState>, slot: u32, env: u32| -> wasmtime::Result<u32> {
            let call = caller
                .get_export("oxeon_call")
                .and_then(|e| e.into_func())
                .ok_or_else(|| wasmtime::Error::msg("the mod has no `oxeon_call`"))?
                .typed::<(u32, u32), ()>(&caller)?;
            let (start, saved) = {
                let state = caller.data();
                (state.calls.len(), state.saved_log_args.len())
            };
            let Err(e) = call.call(&mut caller, (slot, env)) else {
                return Ok(1);
            };
            let fuel_left = caller
                .get_export(FUEL_GLOBAL)
                .and_then(|g| g.into_global())
                .and_then(|g| g.get(&mut caller).i64());
            let unwinding = caller
                .get_export(crate::UNWINDING_GLOBAL)
                .and_then(|g| g.into_global())
                .and_then(|g| g.get(&mut caller).i32())
                == Some(1);
            let trap = e.downcast_ref::<Trap>();
            if !crate::catchable(
                trap.is_some_and(panic_trap),
                trap == Some(&Trap::OutOfFuel) || fuel_left.is_some_and(|f| f < 0),
                unwinding,
                &caller.data().calls[start..],
            ) {
                return Err(e);
            }
            // The drops in the closure's frames that are still to run (a
            // trap's: a panic ran them already).
            if let Some(unwind) = caller
                .get_export(crate::UNWIND_EXPORT)
                .and_then(|e| e.into_func())
            {
                unwind.typed::<(), ()>(&caller)?.call(&mut caller, ())?;
            }
            let state = caller.data_mut();
            state.log_args.clear();
            state.saved_log_args.truncate(saved);
            let raw = match trap {
                Some(trap) => trap.to_string(),
                None => e.root_cause().to_string(),
            };
            state.caught = Some(crate::Caught::take(
                &mut state.calls,
                start,
                &mut state.log_sink,
                &raw,
            ));
            Ok(0)
        },
    )?;
    linker.func_wrap(
        "oxeon",
        "exit",
        |mut caller: Caller<'_, HostState>, code: i32| {
            caller.data_mut().calls.push(HostCall::Exit { code });
        },
    )?;
    linker.func_wrap(
        "oxeon",
        "out_of_memory",
        |mut caller: Caller<'_, HostState>, bytes: u32| {
            caller
                .data_mut()
                .calls
                .push(HostCall::OutOfMemory { bytes });
        },
    )?;
    linker.func_wrap(
        "oxeon",
        "despawn",
        |mut caller: Caller<'_, HostState>, entity: u64| -> wasmtime::Result<()> {
            record(&mut caller, 0)?;
            caller.data_mut().calls.push(HostCall::Despawn(entity));
            Ok(())
        },
    )?;
    Ok(linker)
}

fn kind_of(ty: &ValType) -> Option<ValueKind> {
    Some(match ty {
        ValType::I32 => ValueKind::I32,
        ValType::I64 => ValueKind::I64,
        ValType::F32 => ValueKind::F32,
        ValType::F64 => ValueKind::F64,
        _ => return None,
    })
}

fn to_val(v: Value) -> Val {
    match v {
        Value::I32(v) => Val::I32(v),
        Value::I64(v) => Val::I64(v),
        Value::F32(v) => Val::F32(v.to_bits()),
        Value::F64(v) => Val::F64(v.to_bits()),
    }
}

fn from_val(v: &Val) -> Option<Value> {
    Some(match v {
        Val::I32(v) => Value::I32(*v),
        Val::I64(v) => Value::I64(*v),
        Val::F32(bits) => Value::F32(f32::from_bits(*bits)),
        Val::F64(bits) => Value::F64(f64::from_bits(*bits)),
        _ => return None,
    })
}
