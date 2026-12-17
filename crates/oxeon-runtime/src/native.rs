//! The native backend: Wasmtime, which compiles modules to machine code.

use wasmtime::{
    AsContext, AsContextMut, Caller, Config, Engine, Extern, Instance, Linker, Module, Store, Trap,
    Val, ValType,
};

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
    /// The host extensions it can give programs whose sandbox grants them.
    extensions: Vec<std::sync::Arc<dyn oxeon_host::Extension>>,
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
    // A program's threads share its memory: the runner has Wasmtime's
    // threads too, and the same settings.
    #[cfg(feature = "wasi")]
    wasm_config.wasm_threads(true).shared_memory(true);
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
            extensions: Vec::new(),
            _ticker: ticker,
        })
    }

    /// Adds a host extension (docs/PROGRAMS.md, section 7), which programs
    /// whose sandbox grants it (`ext:<name>`) can use.
    pub fn add_extension(&mut self, extension: std::sync::Arc<dyn oxeon_host::Extension>) {
        self.extensions.push(extension);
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
        self.precompile_for(wasm, &target_lexicon::HOST.to_string())
    }

    /// [`Runtime::precompile`] for another platform, by its target triple
    /// (`aarch64-unknown-linux-gnu`): that platform's baseline CPU.
    #[cfg(feature = "compiler")]
    pub fn precompile_for(&self, wasm: &[u8], triple: &str) -> Result<Vec<u8>, RuntimeError> {
        let mut config = engine_config(&self.config);
        config
            .target(triple)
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
        // The editor's calls, only where the editor gives them: to its
        // plugins, with the machine's grants (docs/EDITOR.md, "Grants") or
        // without. Only the editor's app sets `editor_calls`, and it runs
        // no other program.
        crate::check_editor(
            module.imports().map(|i| (i.module(), i.name())),
            self.config.editor_calls,
        )?;
        let os: Vec<String> = module
            .imports()
            .filter_map(|i| match i.module() {
                crate::WASI_MODULE => Some(i.name().to_owned()),
                crate::NET_MODULE
                | crate::THREAD_MODULE
                | crate::PROCESS_MODULE
                | crate::TERM_MODULE => Some(format!("{}/{}", i.module(), i.name())),
                m if oxeon_host::extension_of(m).is_some() => {
                    Some(format!("{}/{}", i.module(), i.name()))
                }
                _ => None,
            })
            .collect();
        crate::check_wasi(os.iter().map(String::as_str), grants)?;
        Ok(LoadedModule {
            module,
            format_sites: std::sync::Arc::new(crate::format_sites(wasm)),
            panics: std::sync::Arc::new(crate::Panics::read(wasm)),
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
        // Grants that would let it change what it runs, refused together.
        let process = crate::process::resolve_grants(grants).map_err(RuntimeError::Instantiate)?;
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
        let processes =
            crate::process::ProcessState::new(grants, process, self.config.max_memory_bytes);
        let mut net =
            crate::net::NetState::new(grants.connect.clone(), grants.listen.clone(), processes);
        // (One for its connections and its children, which share its
        // calls' ends.)
        net.plugin = net.processes.plugin.clone();
        net.terminal = crate::term::TermState::new(grants);
        // The host extensions it uses, which it must be granted (checked
        // when it loaded) and this runtime must have.
        let mut used: Vec<&str> = module
            .module
            .imports()
            .filter_map(|i| oxeon_host::extension_of(i.module()))
            .collect();
        used.dedup();
        for name in &used {
            if !self.extensions.iter().any(|e| e.name() == *name) {
                return Err(RuntimeError::Instantiate(format!(
                    "the program uses the host extension `{name}`, which this runner doesn't have"
                )));
            }
        }
        // What it may reach, as its extensions see it: an extension that
        // opens files takes their places from it.
        let wanted = self
            .extensions
            .iter()
            .any(|e| grants.extensions.iter().any(|g| g == e.name()));
        let sandbox = if wanted {
            oxeon_host::Sandbox {
                dirs: dirs
                    .iter()
                    .map(|d| oxeon_host::SandboxDir::new(&d.host, &d.guest, d.write))
                    .collect::<std::io::Result<Vec<_>>>()
                    .map_err(|e| {
                        RuntimeError::Instantiate(format!(
                            "could not find a granted directory for the host extensions: {e}"
                        ))
                    })?,
                max_memory: self.config.max_memory_bytes,
                fuel_limited: self.config.fuel_per_instance < crate::UNLIMITED_FUEL,
            }
        } else {
            oxeon_host::Sandbox::default()
        };
        net.extensions = std::sync::Arc::new(
            self.extensions
                .iter()
                .filter(|e| grants.extensions.iter().any(|g| g == e.name()))
                .map(|e| {
                    (
                        e.name().to_owned(),
                        std::sync::Mutex::new(e.state(&sandbox)),
                    )
                })
                .collect(),
        );
        self.instantiate_inner(module, Some((wasi.build_p1(), net, grants.threads)))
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
        _wasi: Option<()>,
    ) -> Result<ModInstance, RuntimeError> {
        self.instantiate_inner(module, None)
    }

    /// An instance; a program's (`os`) with its operating system: WASI's
    /// context, its connections and how many threads it may start.
    fn instantiate_inner(
        &self,
        module: &LoadedModule,
        #[cfg(feature = "wasi")] os: Option<(
            wasmtime_wasi::p1::WasiP1Ctx,
            crate::net::NetState,
            usize,
        )>,
    ) -> Result<ModInstance, RuntimeError> {
        let instantiate = |e: wasmtime::Error| RuntimeError::Instantiate(format!("{e:#}"));
        // A module whose memory threads share imports it.
        let shared_memory = module.module.imports().find_map(|i| match i.ty() {
            wasmtime::ExternType::Memory(m) if i.module() == "env" && m.is_shared() => Some(m),
            _ => None,
        });
        #[cfg(feature = "wasi")]
        let program = os.is_some();
        #[cfg(not(feature = "wasi"))]
        let program = false;
        if shared_memory.is_some() && !program {
            return Err(RuntimeError::Instantiate(
                "a module whose memory threads share runs only as a program".to_owned(),
            ));
        }
        #[cfg(feature = "wasi")]
        let (wasi, net, thread_limit) = match os {
            Some((ctx, net, limit)) => (
                Some(if shared_memory.is_some() {
                    crate::threads::Wasi::shared(ctx)
                } else {
                    crate::threads::Wasi::Own(Box::new(ctx))
                }),
                net,
                limit,
            ),
            None => (None, crate::net::NetState::default(), 0),
        };
        let state = HostState {
            #[cfg(feature = "wasi")]
            wasi,
            #[cfg(feature = "wasi")]
            net: net.clone(),
            limits: wasmtime::StoreLimitsBuilder::new()
                .memory_size(self.config.max_memory_bytes)
                // Growing past the limit fails (`memory.grow` gives -1), as
                // in WebAssembly: Oxeon's allocator then tells the host
                // (`out_of_memory`) before it traps.
                .trap_on_grow_failure(false)
                .build(),
            rng: Some(crate::Rng::new(self.config.random_seed)),
            format_sites: module.format_sites.clone(),
            panics: module.panics.clone(),
            backtraces: self.config.backtraces,
            recorded: crate::Recorded::new(&self.config),
            ..HostState::default()
        };
        let mut store = Store::new(&self.engine, state);
        store.limiter(|state| &mut state.limits);
        if let Some(limit) = self.config.call_time_limit {
            // Setting up its memory runs code too.
            store.set_epoch_deadline(deadline_ticks(limit));
        }
        #[cfg(feature = "wasi")]
        if let Some(p) = &store.data().net.plugin {
            p.call_starts(self.config.call_time_limit);
        }
        // Before instantiating: setting up memory can use fuel (on some
        // platforms, data segments are copied by compiled code).
        let backstop = self.config.fuel_per_instance.saturating_mul(BACKSTOP);
        store.set_fuel(backstop).map_err(instantiate)?;
        #[allow(unused_mut)]
        let mut linker = host_functions(&self.engine).map_err(instantiate)?;
        // (Not to a module whose memory threads share: a plugin has none.)
        if self.config.editor_calls && shared_memory.is_none() {
            crate::editor::add_to_linker(&mut linker).map_err(instantiate)?;
        }
        // Only a program's instance links WASI.
        #[cfg(feature = "wasi")]
        if program {
            fn wasi(s: &mut HostState) -> &mut wasmtime_wasi::p1::WasiP1Ctx {
                s.wasi
                    .as_mut()
                    .expect("a program's instance has WASI")
                    .ctx()
            }
            // An editor plugin's file operations suspend its call while
            // they wait (`Bounded`); a program's and a game's block.
            let plugin = shared_memory.is_none() && net.plugin.is_some();
            if plugin {
                wasmtime_wasi::p1::add_to_linker_async(&mut linker, wasi)
            } else {
                wasmtime_wasi::p1::add_to_linker_sync(&mut linker, wasi)
            }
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
            crate::tls::add_to_linker(&mut linker).map_err(instantiate)?;
            crate::threads::add_to_linker(&mut linker).map_err(instantiate)?;
            crate::process::add_to_linker(&mut linker).map_err(instantiate)?;
            crate::term::add_to_linker(&mut linker).map_err(instantiate)?;
            // An editor plugin's waits on the machine suspend its call
            // instead of holding the editor's frame (`crate::machine`).
            if plugin {
                linker.allow_shadowing(true);
                crate::process::add_async_to_linker(&mut linker).map_err(instantiate)?;
                add_async_unwinding(&mut linker).map_err(instantiate)?;
                crate::net::add_async_to_linker(&mut linker).map_err(instantiate)?;
                #[cfg(feature = "tls")]
                crate::tls::add_async_to_linker(&mut linker).map_err(instantiate)?;
                linker
                    .func_wrap_async("wasi_snapshot_preview1", "poll_oneoff", poll_oneoff_async)
                    .map_err(instantiate)?;
                linker.allow_shadowing(false);
                store.data_mut().asynchronous = true;
            }
            // The host extensions the program was granted, by their index
            // in its state's list.
            for (index, (name, _)) in net.extensions.iter().enumerate() {
                if let Some(ext) = self.extensions.iter().find(|e| e.name() == name) {
                    crate::extensions::add_to_linker(&mut linker, &self.engine, index, &**ext)
                        .map_err(instantiate)?;
                }
            }
        }
        // Threads share one memory, which the host makes: as big as the
        // module may grow it, within the limit (a memory made by the host
        // isn't the store's, so the limit is its maximum).
        #[cfg(feature = "wasi")]
        if let Some(ty) = &shared_memory {
            let page = 65536u64;
            let limit = self.config.max_memory_bytes as u64 / page;
            if ty.minimum() > limit {
                return Err(RuntimeError::Instantiate(format!(
                    "the module's memory starts at {} bytes, more than the limit of {}",
                    ty.minimum() * page,
                    self.config.max_memory_bytes
                )));
            }
            let maximum = ty.maximum().map_or(limit, |m| m.min(limit));
            let memory = wasmtime::SharedMemory::new(
                &self.engine,
                wasmtime::MemoryType::shared(ty.minimum() as u32, maximum as u32)
                    .map_err(instantiate)?,
            )
            .map_err(instantiate)?;
            let template = store
                .data()
                .wasi
                .as_ref()
                .and_then(|w| w.shared_ctx())
                .expect("a threads program's WASI is shared");
            let thread = crate::threads::ThreadShared::start(crate::threads::Parts {
                engine: self.engine.clone(),
                module: module.module.clone(),
                linker: linker.clone(),
                memory: memory.clone(),
                wasi: template,
                net,
                format_sites: module.format_sites.clone(),
                panics: module.panics.clone(),
                config: self.config.clone(),
                backstop,
                limit: thread_limit,
            });
            // From the start: `main` alone can wait for good too.
            thread.shared.watch();
            store.data_mut().thread = Some(thread);
            crate::threads::hook(&mut store);
            linker
                .define(&store, "env", "memory", memory)
                .map_err(instantiate)?;
        }
        #[cfg(feature = "wasi")]
        if shared_memory.is_none() && store.data().net.plugin.is_some() {
            plugin_hook(&mut store);
        }
        #[cfg(feature = "wasi")]
        let instance = if store.data().asynchronous {
            // Not `Bounded`: an Oxeon module has no start function, so
            // instantiating runs none of the plugin's code nor any file
            // operation; bounding it would start the file runtime at load
            // (and refuse the load where none can start).
            crate::machine::block_on(linker.instantiate_async(&mut store, &module.module))
        } else {
            linker.instantiate(&mut store, &module.module)
        };
        #[cfg(not(feature = "wasi"))]
        let instance = linker.instantiate(&mut store, &module.module);
        let instance = instance.map_err(|e| RuntimeError::Instantiate(e.to_string()))?;
        let mut instance = ModInstance {
            store,
            instance,
            fuel: self.config.fuel_per_instance,
            time_limit: self.config.call_time_limit,
        };
        // The memory's setup: its string literals.
        if shared_memory.is_some() {
            instance.call("oxeon_init", &[])?;
        }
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
    let due = match poll_due(&mut caller, subs, count) {
        Ok(due) => due,
        Err(e) => return e,
    };
    let soonest = due.iter().map(|d| d.1).min().expect("a subscription");
    let now = std::time::Instant::now();
    if soonest > now {
        std::thread::sleep(soonest - now);
    }
    poll_written(&mut caller, &due, events, written)
}

/// [`poll_oneoff`] for an editor plugin: the sleep is on its machine
/// thread, no longer than its bound (`PluginBounds::wait`), and its call
/// suspends meanwhile instead of holding the editor's frame.
#[cfg(feature = "wasi")]
fn poll_oneoff_async<'a>(
    mut caller: Caller<'a, HostState>,
    (subs, events, count, written): (i32, i32, i32, i32),
) -> Box<dyn std::future::Future<Output = i32> + Send + 'a> {
    Box::new(async move {
        let due = match poll_due(&mut caller, subs, count) {
            Ok(due) => due,
            Err(e) => return e,
        };
        let soonest = due.iter().map(|d| d.1).min().expect("a subscription");
        let now = std::time::Instant::now();
        if soonest > now {
            let wait = sleep_within(caller.data().net.plugin.as_deref(), soonest - now);
            // The sleep is a wait on a channel the cancel closes: a call
            // dropped meanwhile (the plugin unloaded or reloaded) frees
            // the machine thread at once.
            let (cancel, slept) = std::sync::mpsc::channel::<()>();
            let sleep = move || {
                let _ = slept.recv_timeout(wait);
            };
            if on_machine(&mut caller, sleep, move || drop(cancel))
                .await
                .is_none()
            {
                return 6; // EAGAIN: no thread to sleep on.
            }
        }
        poll_written(&mut caller, &due, events, written)
    })
}

/// How long an editor plugin's sleep that wants `wanted` lasts: no longer
/// than its bound ([`crate::PluginBounds::wait`]), and, in a call that
/// can't suspend (an observer's, a nested one: it holds the frame), no
/// longer than what's left of the call ([`crate::PluginWaits::wait`]).
#[cfg(feature = "wasi")]
fn sleep_within(
    plugin: Option<&crate::PluginWaits>,
    wanted: std::time::Duration,
) -> std::time::Duration {
    match plugin {
        None => wanted,
        Some(p) if p.may_suspend() => wanted.min(p.bounds.wait),
        Some(p) => p.within(wanted.min(p.bounds.wait)),
    }
}

/// Runs `job` on an editor plugin's machine thread, its call suspended
/// meanwhile, the wait not counted against its time limit: `None` if no
/// thread could start. `cancel` ends what it waits for, should the call
/// be dropped first ([`crate::machine::Machine::run`]).
#[cfg(feature = "wasi")]
pub(crate) async fn on_machine<T: Send + 'static>(
    caller: &mut Caller<'_, HostState>,
    job: impl FnOnce() -> T + Send + 'static,
    cancel: impl FnOnce() + Send + 'static,
) -> Option<T> {
    let plugin = caller.data().net.plugin.clone()?;
    // (Bounded by its job: not a file operation's wait, `Bounded`.)
    struct Waits<'p>(&'p crate::PluginWaits);
    impl Drop for Waits<'_> {
        fn drop(&mut self) {
            self.0.set_on_machine(false);
        }
    }
    plugin.set_on_machine(true);
    let _waits = Waits(&plugin);
    // A call run to its end on the frame (an observer's, a nested one)
    // isn't suspended: its wait still counts against its time limit
    // (`PluginWaits::wait`, what's left of it), as it holds the frame.
    if !plugin.may_suspend() {
        return Some(plugin.machine.run(job, cancel)?.await);
    }
    // (First, so the job's bound is the plugin's alone.)
    let left = plugin.suspends();
    let Some(done) = plugin.machine.run(job, cancel) else {
        plugin.resumes(left);
        return None;
    };
    let value = done.await;
    plugin.resumes(left);
    if let Some(left) = left {
        caller
            .as_context_mut()
            .set_epoch_deadline(deadline_ticks(left));
    }
    Some(value)
}

/// How long an editor plugin's file operation may wait on the frame before
/// its call suspends: most end in microseconds, and cost no frame.
#[cfg(feature = "wasi")]
const QUICK_FILE_OP: std::time::Duration = std::time::Duration::from_millis(2);

/// An editor plugin's call (Wasmtime's `call_async`), its WASI file
/// operations bounded. Wasmtime's WASI runs each on a blocking thread of
/// the plugin's (`crate::machine::FileOps`, entered for each poll), and the
/// call's fiber suspends until it returns. One that hasn't returned within
/// [`QUICK_FILE_OP`] suspends the call, polled across frames, the wait not
/// counted against its time limit ([`crate::PluginWaits::stall`]) and
/// bound by [`crate::PluginBounds::wait`]; in a call that can't suspend (an
/// observer's, a nested one), it holds the frame within what's left of the
/// call. Past either, the operation is given up (its thread stays until
/// the machine answers, `FileOps::abandon`) and the call fails with
/// `TimedOut`; with too many stuck, one that would wait fails at once.
#[cfg(feature = "wasi")]
pub(crate) struct Bounded<F> {
    plugin: Option<std::sync::Arc<crate::PluginWaits>>,
    call: std::pin::Pin<Box<F>>,
}

#[cfg(feature = "wasi")]
impl<F> Bounded<F> {
    pub(crate) fn new(plugin: Option<std::sync::Arc<crate::PluginWaits>>, call: F) -> Bounded<F> {
        Bounded {
            plugin,
            call: Box::pin(call),
        }
    }
}

/// Wakes the thread polling a call (as well as whoever polls it): a file
/// operation's thread ended while it waited on the frame.
#[cfg(feature = "wasi")]
struct WakeHere {
    thread: std::thread::Thread,
    woke: std::sync::atomic::AtomicBool,
    outer: std::task::Waker,
}

#[cfg(feature = "wasi")]
impl std::task::Wake for WakeHere {
    fn wake(self: std::sync::Arc<Self>) {
        self.wake_by_ref();
    }

    fn wake_by_ref(self: &std::sync::Arc<Self>) {
        self.woke.store(true, std::sync::atomic::Ordering::SeqCst);
        self.thread.unpark();
        self.outer.wake_by_ref();
    }
}

#[cfg(feature = "wasi")]
impl<F, R> std::future::Future for Bounded<F>
where
    F: std::future::Future<Output = wasmtime::Result<R>>,
{
    type Output = wasmtime::Result<R>;

    fn poll(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<wasmtime::Result<R>> {
        use std::sync::atomic::Ordering::SeqCst;
        use std::task::Poll;
        use std::time::Instant;
        let this = &mut *self;
        let Some(p) = this.plugin.clone() else {
            return this.call.as_mut().poll(cx);
        };
        // No runtime for its file operations could start and none is left:
        // refused, as with too many stuck, before any starts on Wasmtime's
        // own. Only a call's first poll meets this: `FileOps::handle` lets
        // a runtime go only once the next has started, so a call already
        // running keeps one (unless one of its own was given up: then it
        // has failed already).
        let Some((ops, held)) = p.files.handle() else {
            return Poll::Ready(Err(wasmtime::Error::msg(
                "the plugin's call was refused: no thread for its file operations could start",
            )));
        };
        let _entered = ops.enter();
        // The operation's start on the frame, for each operation.
        let mut since = Instant::now();
        loop {
            let here = std::sync::Arc::new(WakeHere {
                thread: std::thread::current(),
                woke: std::sync::atomic::AtomicBool::new(false),
                outer: cx.waker().clone(),
            });
            let waker = std::task::Waker::from(here.clone());
            if let Poll::Ready(r) = this
                .call
                .as_mut()
                .poll(&mut std::task::Context::from_waker(&waker))
            {
                return Poll::Ready(r);
            }
            // A wait on the machine thread has its own bound.
            if p.on_machine() {
                return Poll::Pending;
            }
            // A file operation waits on its thread.
            if held {
                return Poll::Ready(Err(wasmtime::Error::msg(format!(
                    "the plugin's file operation was refused: {} of its operations are still \
                     stuck on the machine (a FIFO or device that doesn't answer, a hung disk), \
                     each past its bound; more can run once one of them returns",
                    crate::machine::STUCK_FILE_OPS
                ))));
            }
            let given_up = || {
                p.files.abandon();
                p.unstall();
                std::task::Poll::Ready(Err(wasmtime::Error::from(Trap::Interrupt)))
            };
            if let Some(stalled) = p.stalled_since() {
                if stalled.elapsed() >= p.bounds.wait {
                    return given_up();
                }
                return Poll::Pending;
            }
            // On the frame: within a moment if it may suspend after, else
            // within what's left of the call, but never less than that
            // moment: an operation that starts at or past the call's end (an
            // unwind's after its call ran out) and returns at once isn't
            // given up and counted stuck.
            let suspends = p.may_suspend();
            let quick = since + QUICK_FILE_OP;
            let ends = if suspends {
                quick
            } else {
                p.ends().map_or(since + p.bounds.wait, |e| e.max(quick))
            };
            while !here.woke.load(SeqCst) {
                let now = Instant::now();
                if now < ends {
                    std::thread::park_timeout(ends - now);
                } else if suspends {
                    p.stall();
                    return Poll::Pending;
                } else {
                    return given_up();
                }
            }
            // It returned: the call goes on, to its next operation.
            since = Instant::now();
        }
    }
}

/// `poll_oneoff`'s subscriptions at `subs`, `count` of them: each one's
/// user data and when it's due. Each clock's time is relative, or, for
/// the wall clock, absolute. Waiting on files isn't supported (`ENOTSUP`).
#[cfg(feature = "wasi")]
fn poll_due(
    caller: &mut Caller<'_, HostState>,
    subs: i32,
    count: i32,
) -> Result<Vec<(u64, std::time::Instant)>, i32> {
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
    const EFAULT: i32 = 21;
    const EINVAL: i32 = 28;
    const ENOTSUP: i32 = 58;
    let Some(memory) = GuestMemory::of(caller) else {
        return Err(EFAULT);
    };
    let count = count as u32 as usize;
    if count == 0 || count > 1024 {
        return Err(EINVAL);
    }
    let mut table = vec![0u8; count * 48];
    if !memory.read(&*caller, subs as u32 as usize, &mut table) {
        return Err(EFAULT);
    }
    let start = Instant::now();
    let u64_at =
        |s: &[u8], at: usize| u64::from_le_bytes(s[at..at + 8].try_into().expect("8 bytes"));
    // Each subscription's user data and when it's due.
    let mut due = Vec::with_capacity(count);
    for sub in table.as_chunks::<48>().0 {
        // Tag 0: a clock. 1 and 2 wait on files.
        if sub[8] != 0 {
            return Err(ENOTSUP);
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
            _ => return Err(EINVAL),
        };
        due.push((u64_at(sub, 0), start + wait));
    }
    Ok(due)
}

/// Writes an event at `events` for each subscription in `due` that's due
/// now, and their number at `written`.
#[cfg(feature = "wasi")]
fn poll_written(
    caller: &mut Caller<'_, HostState>,
    due: &[(u64, std::time::Instant)],
    events: i32,
    written: i32,
) -> i32 {
    const EFAULT: i32 = 21;
    let Some(memory) = GuestMemory::of(caller) else {
        return EFAULT;
    };
    // An event for each subscription that's due: its user data, no error,
    // and the type 0 (a clock).
    let now = std::time::Instant::now();
    let mut out = Vec::new();
    for (data, when) in due {
        if *when <= now {
            let mut event = [0u8; 32];
            event[..8].copy_from_slice(&data.to_le_bytes());
            out.extend_from_slice(&event);
        }
    }
    let n = (out.len() / 32) as u32;
    if !memory.write(&mut *caller, events as u32 as usize, &out)
        || !memory.write(&mut *caller, written as u32 as usize, &n.to_le_bytes())
    {
        return EFAULT;
    }
    0
}

/// Ends an editor plugin's call as its time limit does when a host
/// function returns past it: a wait the limit cut short
/// ([`crate::PluginWaits::within`]) never lets the call run on, as the
/// epoch's check would only come a tick or two later.
#[cfg(feature = "wasi")]
fn plugin_hook(store: &mut Store<HostState>) {
    store.call_hook(|state, hook| {
        if !matches!(hook, wasmtime::CallHook::ReturningFromHost) {
            return Ok(());
        }
        let Some(p) = state.data().net.plugin.clone() else {
            return Ok(());
        };
        // A file operation that suspended the call returns: the wait
        // wasn't the plugin's code (`Bounded`), its end moves on.
        p.unstall();
        if p.ended() {
            return Err(Trap::Interrupt.into());
        }
        Ok(())
    });
    // The epoch's deadline, set when the call started, follows the call's
    // end where a suspended wait moved it.
    store.epoch_deadline_callback(|state| {
        let now = std::time::Instant::now();
        match state.data().net.plugin.as_ref().and_then(|p| p.ends()) {
            Some(end) if end > now => Ok(wasmtime::UpdateDeadline::Continue(deadline_ticks(
                end - now,
            ))),
            _ => Ok(wasmtime::UpdateDeadline::Interrupt),
        }
    });
}

/// A module's exported memory: its own, or the one its threads share.
pub(crate) enum GuestMemory {
    Own(wasmtime::Memory),
    Shared(wasmtime::SharedMemory),
}

impl GuestMemory {
    /// The memory the calling module exports.
    pub(crate) fn of(caller: &mut Caller<'_, HostState>) -> Option<GuestMemory> {
        match caller.get_export("memory")? {
            Extern::Memory(m) => Some(GuestMemory::Own(m)),
            Extern::SharedMemory(m) => Some(GuestMemory::Shared(m)),
            _ => None,
        }
    }

    /// Copies the bytes at `at` into `out`; false if they aren't all in it.
    pub(crate) fn read(&self, store: impl AsContext, at: usize, out: &mut [u8]) -> bool {
        match self {
            GuestMemory::Own(m) => m.read(store, at, out).is_ok(),
            GuestMemory::Shared(m) => {
                let Some(bytes) = at
                    .checked_add(out.len())
                    .and_then(|end| m.data().get(at..end))
                else {
                    return false;
                };
                // SAFETY: the range is in the memory, and `UnsafeCell<u8>`
                // has `u8`'s layout. Another thread may write the bytes
                // meanwhile, as one may while any host function reads them:
                // the copy is then of what it wrote, in part.
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        bytes.as_ptr().cast::<u8>(),
                        out.as_mut_ptr(),
                        out.len(),
                    );
                }
                true
            }
        }
    }

    /// Its size in bytes.
    pub(crate) fn size(&self, store: impl AsContext) -> usize {
        match self {
            GuestMemory::Own(m) => m.data_size(store),
            GuestMemory::Shared(m) => m.data_size(),
        }
    }

    /// Writes `bytes` at `at`; false if they don't all fit.
    pub(crate) fn write(&self, store: impl AsContextMut, at: usize, bytes: &[u8]) -> bool {
        match self {
            GuestMemory::Own(m) => m.write(store, at, bytes).is_ok(),
            GuestMemory::Shared(m) => {
                let Some(to) = at
                    .checked_add(bytes.len())
                    .and_then(|end| m.data().get(at..end))
                else {
                    return false;
                };
                // SAFETY: as in `read`; the cells are written through
                // their own pointer.
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        bytes.as_ptr(),
                        std::cell::UnsafeCell::raw_get(to.as_ptr()),
                        bytes.len(),
                    );
                }
                true
            }
        }
    }
}

pub struct LoadedModule {
    module: Module,
    /// The messages its `format!` calls fill in.
    format_sites: std::sync::Arc<Vec<Vec<oxeon_syntax::format::Piece>>>,
    /// Each panic's text before its message, for a panic hook.
    panics: std::sync::Arc<crate::Panics>,
}

impl LoadedModule {
    /// Whether it makes the editor's calls (imports `oxeon_editor`).
    pub fn calls_editor(&self) -> bool {
        self.module
            .imports()
            .any(|i| i.module() == oxeon_host::Module::Editor.name())
    }

    /// Whether it exports the function `name` taking nothing and returning
    /// nothing (an editor plugin's command's handler).
    pub fn exports_unit_fn(&self, name: &str) -> bool {
        self.module
            .get_export(name)
            .and_then(|e| {
                e.func()
                    .map(|f| f.params().len() == 0 && f.results().len() == 0)
            })
            .unwrap_or(false)
    }
}

pub struct ModInstance {
    store: Store<HostState>,
    instance: Instance,
    /// The fuel budget [`ModInstance::refuel`] restores.
    fuel: u64,
    time_limit: Option<std::time::Duration>,
}

impl ModInstance {
    pub(crate) fn from_parts(
        store: Store<HostState>,
        instance: Instance,
        fuel: u64,
        time_limit: Option<std::time::Duration>,
    ) -> ModInstance {
        ModInstance {
            store,
            instance,
            fuel,
            time_limit,
        }
    }

    /// What its own fuel count has left (not the pool its threads share).
    #[cfg(feature = "wasi")]
    pub(crate) fn fuel_count(&mut self) -> u64 {
        self.global_i64(FUEL_GLOBAL).map_or(0, |f| f.max(0) as u64)
    }

    /// Sets an exported mutable `i64` global; false if the module has none.
    pub(crate) fn set_global_i64(&mut self, name: &str, value: i64) -> bool {
        match self.instance.get_global(&mut self.store, name) {
            Some(global) => global.set(&mut self.store, Val::I64(value)).is_ok(),
            None => false,
        }
    }

    /// What the program does when one of its threads fails in a way that
    /// ends it (out of fuel or memory, a stack overflow, a deadlock, or
    /// `exit`): by default, it says so and ends the process (status 101,
    /// or `exit`'s).
    #[cfg(feature = "wasi")]
    pub fn set_thread_failure(&mut self, failure: crate::ThreadFailure) {
        if let Some(t) = &self.store.data().thread {
            *t.shared.failure.lock().unwrap_or_else(|e| e.into_inner()) = failure;
        }
    }

    /// Calls an exported `fn() -> i32`.
    pub fn call_i32(&mut self, name: &str) -> Result<i32, RuntimeError> {
        match self.call(name, &[])?.as_slice() {
            [Value::I32(v)] => Ok(*v),
            _ => Err(RuntimeError::MissingExport(name.to_owned())),
        }
    }

    /// Calls an exported function with numeric arguments. An editor
    /// plugin's instance (whose waits on the machine suspend its call,
    /// [`ModInstance::call_async`]) runs it to its end here.
    pub fn call(&mut self, name: &str, args: &[Value]) -> Result<Vec<Value>, RuntimeError> {
        #[cfg(feature = "wasi")]
        if self.store.data().asynchronous {
            if let Some(p) = &self.store.data().net.plugin {
                p.set_off_frame(false);
            }
            return crate::machine::block_on(self.call_async(name, args));
        }
        let (func, args, mut results, stack) = self.begin(name, args)?;
        if let Err(e) = func.call(&mut self.store, &args, &mut results) {
            let (overflowed, unwind) = self.unwinds(&e, stack);
            if let Some(unwind) = unwind {
                let _ = unwind.call(&mut self.store, &[], &mut []);
            }
            return Err(self.failed(e, stack, overflowed));
        }
        Ok(results.iter().filter_map(from_val).collect())
    }

    /// Whether its calls run on a fiber, an editor plugin's: its waits on
    /// the machine suspend them ([`ModInstance::call_async`]).
    pub fn is_async(&self) -> bool {
        #[cfg(feature = "wasi")]
        return self.store.data().asynchronous;
        #[cfg(not(feature = "wasi"))]
        false
    }

    /// [`ModInstance::call`] for an editor plugin's instance: the call
    /// suspends while it waits on the machine (a child, its pipes, a
    /// sleep: `crate::machine`), and its time limit counts only its own
    /// code. Polled once a frame, it never holds the frame.
    #[cfg(feature = "wasi")]
    pub async fn call_async(
        &mut self,
        name: &str,
        args: &[Value],
    ) -> Result<Vec<Value>, RuntimeError> {
        let (func, args, mut results, stack) = self.begin(name, args)?;
        let plugin = self.store.data().net.plugin.clone();
        let call = func.call_async(&mut self.store, &args, &mut results);
        if let Err(e) = Bounded::new(plugin.clone(), call).await {
            let (overflowed, unwind) = self.unwinds(&e, stack);
            if let Some(unwind) = unwind {
                // Its drops' file operations are bound as the call's are.
                let unwind = unwind.call_async(&mut self.store, &[], &mut []);
                let _ = Bounded::new(plugin, unwind).await;
            }
            return Err(self.failed(e, stack, overflowed));
        }
        Ok(results.iter().filter_map(from_val).collect())
    }

    /// [`ModInstance::call_async`] on an instance it owns until the call
    /// ends, then gives back: a future a system can keep between frames.
    #[cfg(feature = "wasi")]
    pub fn into_call(
        mut self,
        name: String,
        args: Vec<Value>,
    ) -> impl std::future::Future<Output = (ModInstance, Result<Vec<Value>, RuntimeError>)>
    + Send
    + 'static {
        if let Some(p) = &self.store.data().net.plugin {
            p.set_off_frame(true);
        }
        async move {
            let result = self.call_async(&name, &args).await;
            (self, result)
        }
    }

    /// A call's start: the function, its arguments and results, and where
    /// the stack was.
    #[allow(clippy::type_complexity)]
    fn begin(
        &mut self,
        name: &str,
        args: &[Value],
    ) -> Result<(wasmtime::Func, Vec<Val>, Vec<Val>, Option<i32>), RuntimeError> {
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
        let results: Vec<Val> = ty.results().map(|_| Val::I32(0)).collect();
        if let Some(limit) = self.time_limit {
            self.store.set_epoch_deadline(deadline_ticks(limit));
        }
        // An editor plugin's waits end with the call ([`crate::PluginWaits`]).
        #[cfg(feature = "wasi")]
        if let Some(p) = &self.store.data().net.plugin {
            p.call_starts(self.time_limit);
        }
        let stack = self.global_i32(crate::STACK_GLOBAL);
        Ok((func, args, results, stack))
    }

    /// A call failed with `e`: what runs the drops of the frames it
    /// leaves, if they're to run.
    /// (And whether the stack overflowed.)
    fn unwinds(
        &mut self,
        e: &wasmtime::Error,
        stack: Option<i32>,
    ) -> (bool, Option<wasmtime::Func>) {
        // Where a trap Rust panics on (dividing by zero) happened, if
        // asked (a panic's was recorded when it was called).
        let state = self.store.data();
        if state.backtraces
            && e.downcast_ref::<Trap>().is_some_and(panic_trap)
            && HostCall::panic_in(&state.calls).is_none()
            && let Some(trace) = e.downcast_ref::<wasmtime::WasmBacktrace>()
        {
            let text = backtrace(&state.panics, trace);
            self.store.data_mut().calls.push(HostCall::Backtrace(text));
        }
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
            return (overflowed, Some(unwind));
        }
        (overflowed, None)
    }

    /// A call failed with `e` (its drops run): the instance made ready for
    /// the next call, and why it failed.
    fn failed(&mut self, e: wasmtime::Error, stack: Option<i32>, overflowed: bool) -> RuntimeError {
        self.set_global_i32(crate::UNWIND_GLOBAL, 0);
        self.set_global_i32(crate::UNWINDING_GLOBAL, 0);
        if let Some(sp) = stack {
            self.set_global_i32(crate::STACK_GLOBAL, sp);
        }
        if let (Some(limit), Some(Trap::Interrupt)) = (self.time_limit, e.downcast_ref::<Trap>()) {
            return RuntimeError::TimedOut(limit);
        }
        let out_of_fuel = e.downcast_ref::<Trap>() == Some(&Trap::OutOfFuel)
            || e.downcast_ref::<HostOutOfFuel>().is_some()
            || self.global_i64(FUEL_GLOBAL).is_some_and(|f| f < 0);
        let out_of_memory = HostCall::out_of_memory_in(&self.store.data().calls);
        if let Some(code) = HostCall::exit_in(&self.store.data().calls) {
            return RuntimeError::Exit(code);
        }
        if HostCall::aborted_in(&self.store.data().calls) {
            return RuntimeError::Aborted;
        }
        if out_of_fuel {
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
        }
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
        // A program with threads: they share the budget, from a pool; its
        // instance's count starts with a chunk of it (Wasmtime's backstop
        // stays the whole budget's).
        #[cfg(feature = "wasi")]
        let count = match &self.store.data().thread {
            Some(t) => t.shared.refill(fuel),
            None => fuel,
        };
        #[cfg(not(feature = "wasi"))]
        let count = fuel;
        if let Some(global) = self.instance.get_global(&mut self.store, FUEL_GLOBAL) {
            global
                .set(&mut self.store, Val::I64(count.min(i64::MAX as u64) as i64))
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
        if let Some(Extern::SharedMemory(m)) = self.instance.get_export(&mut self.store, "memory") {
            return if GuestMemory::Shared(m).write(&mut self.store, offset, bytes) {
                Ok(())
            } else {
                Err(RuntimeError::Memory("out of bounds".to_owned()))
            };
        }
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
        let mut bytes = vec![0; len];
        if let Some(Extern::SharedMemory(m)) = self.instance.get_export(&mut self.store, "memory") {
            return if GuestMemory::Shared(m).read(&self.store, offset, &mut bytes) {
                Ok(bytes)
            } else {
                Err(RuntimeError::Memory("out of bounds".to_owned()))
            };
        }
        let memory = self.memory()?;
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

    /// The game's methods the mod's next calls reach through
    /// `oxeon.call_method` ([`crate::MethodCalls`]); `None` takes them away
    /// (a call then fails, saying so).
    pub fn set_methods(&mut self, methods: Option<crate::MethodCalls>) {
        self.store.data_mut().methods = methods;
    }

    /// Runs `f` with `editor` answering the module's editor calls
    /// (`oxeon_editor.call`); outside it, a call gets an `unavailable`
    /// error. Only for a runtime with [`crate::RuntimeConfig::editor_calls`].
    /// `editor` is moved in for the length of `f` and given back with
    /// its result, also when the call traps.
    pub fn with_editor<E: crate::EditorCall, T>(
        &mut self,
        editor: E,
        f: impl FnOnce(&mut ModInstance) -> T,
    ) -> (T, E) {
        crate::editor::with_editor(self, editor, f)
    }

    pub(crate) fn clear_editor_response(&mut self) {
        self.store.data_mut().editor_response = None;
    }

    /// Its [`crate::EditorDoor`]: what's put in answers its editor calls
    /// (when [`ModInstance::with_editor`] gave none).
    pub fn editor_door(&self) -> crate::EditorDoor {
        self.store.data().editor_door.clone()
    }

    pub(crate) fn editor_slot(&mut self) -> &mut Option<Box<dyn crate::EditorCall>> {
        &mut self.store.data_mut().editor
    }

    /// Sends logged messages to `sink` as they're logged (a terminal can show
    /// them while the call runs), instead of recording them as
    /// [`HostCall::Log`]s; `None` records them again. Panics are still
    /// recorded.
    pub fn set_log_sink(&mut self, sink: Option<crate::LogSink>) {
        // A program's threads log to the same sink, a message at a time.
        #[cfg(feature = "wasi")]
        if let Some(t) = &self.store.data().thread {
            let log = t.shared.log.clone();
            let shared = sink.is_some();
            *log.lock().unwrap_or_else(|e| e.into_inner()) = sink;
            self.store.data_mut().log_sink = shared.then(|| crate::threads::forward(log));
            return;
        }
        self.store.data_mut().log_sink = sink;
    }

    /// Sets an exported mutable `i32` global; false if the module has none.
    pub fn set_global_i32(&mut self, name: &str, value: i32) -> bool {
        match self.instance.get_global(&mut self.store, name) {
            Some(global) => global.set(&mut self.store, Val::I32(value)).is_ok(),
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
        let global = self.instance.get_global(&mut self.store, name)?;
        global.get(&mut self.store).i32()
    }

    fn global_i64(&mut self, name: &str) -> Option<i64> {
        let global = self.instance.get_global(&mut self.store, name)?;
        global.get(&mut self.store).i64()
    }

    /// What's left of the call's budget.
    pub fn remaining_fuel(&mut self) -> u64 {
        #[cfg(feature = "wasi")]
        let pool = self
            .store
            .data()
            .thread
            .as_ref()
            .map_or(0, |t| t.shared.pool());
        #[cfg(not(feature = "wasi"))]
        let pool = 0;
        pool + match self.global_i64(FUEL_GLOBAL) {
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
    /// The game's methods, while a system runs.
    methods: Option<crate::MethodCalls>,
    /// The editor's calls, while [`ModInstance::with_editor`] runs.
    pub(crate) editor: Option<Box<dyn crate::EditorCall>>,
    /// Where it's lent to a call between frames (`EditorDoor`).
    pub(crate) editor_door: crate::EditorDoor,
    /// The response of the last editor call, until `response` copies it.
    pub(crate) editor_response: Option<Vec<u8>>,
    /// Arguments set aside by `log_save` while a message formats a value
    /// with messages of its own (your `fmt`); `log_restore` brings them back.
    saved_log_args: Vec<Vec<(u32, u64)>>,
    rng: Option<crate::Rng>,
    limits: wasmtime::StoreLimits,
    format_sites: std::sync::Arc<Vec<Vec<oxeon_syntax::format::Piece>>>,
    /// Each panic's text before its message, for a panic hook.
    panics: std::sync::Arc<crate::Panics>,
    /// The panic `catch` caught last: its site and arguments.
    caught: Option<crate::Caught>,
    /// The program's panic hook is running (a panic in it isn't given to
    /// it again).
    in_panic_hook: bool,
    /// Panics record their backtraces ([`RuntimeConfig::backtraces`]).
    backtraces: bool,
    /// Where each caught panic's message without arguments was written,
    /// in a module that keeps its memory.
    static_messages: std::collections::HashMap<String, u32>,
    /// A program's operating system, through WASI; a mod's is `None`.
    #[cfg(feature = "wasi")]
    wasi: Option<crate::threads::Wasi>,
    /// A program's threads, if its module is made for them.
    #[cfg(feature = "wasi")]
    pub(crate) thread: Option<crate::threads::ThreadState>,
    /// A program's connections, and where it may connect.
    #[cfg(feature = "wasi")]
    pub(crate) net: crate::net::NetState,
    /// An editor plugin's: its calls run on a fiber (`call_async`), and
    /// so do the host's calls back into it ([`call_back`]).
    #[cfg(feature = "wasi")]
    pub(crate) asynchronous: bool,
    /// What the call has recorded so far, against its limits.
    recorded: crate::Recorded,
}

#[cfg(feature = "wasi")]
impl HostState {
    /// The state of an instance for a new thread of a program.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn for_thread(
        thread: crate::threads::ThreadState,
        wasi: Option<crate::threads::Wasi>,
        net: crate::net::NetState,
        format_sites: std::sync::Arc<Vec<Vec<oxeon_syntax::format::Piece>>>,
        panics: std::sync::Arc<crate::Panics>,
        rng: crate::Rng,
        log_sink: Option<crate::LogSink>,
        config: &RuntimeConfig,
    ) -> HostState {
        HostState {
            wasi,
            thread: Some(thread),
            net,
            format_sites,
            panics,
            rng: Some(rng),
            log_sink,
            backtraces: config.backtraces,
            recorded: crate::Recorded::new(config),
            ..HostState::default()
        }
    }

    /// Gives back the WASI context its threads share, if it holds it.
    pub(crate) fn release_wasi(&mut self) {
        if let Some(wasi) = &mut self.wasi {
            wasi.release();
        }
    }
}

/// A backtrace's text (see [`crate::Panics::backtrace`]).
fn backtrace(panics: &crate::Panics, trace: &wasmtime::WasmBacktrace) -> String {
    let frames: Vec<_> = trace
        .frames()
        .iter()
        .map(|f| {
            (
                f.func_index(),
                f.func_name().map(str::to_owned),
                f.func_offset().map(|o| o as u32),
            )
        })
        .collect();
    panics.backtrace(&frames)
}

/// The error a host function gives when the program is out of fuel.
pub(crate) fn out_of_fuel() -> wasmtime::Error {
    wasmtime::Error::new(HostOutOfFuel)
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
    charge(caller, bytes)
}

/// Charges the fuel of a host call that reads `bytes` of the mod's memory
/// ([`crate::host_call_fuel`]), from the module's own count or, for a
/// module without one, Wasmtime's.
pub(crate) fn charge(caller: &mut Caller<'_, HostState>, bytes: usize) -> wasmtime::Result<()> {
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

/// A closure called back through the module's `oxeon_call` (its table
/// slot and environment).
type ClosureCall = wasmtime::TypedFunc<(u32, u32), ()>;

/// The program's panic hook, called back with the panic's text.
type PanicHook = wasmtime::TypedFunc<i64, i32>;

/// `oxeon.panic`'s start: the panic kept, and the program's hook, if it
/// has one, with its argument (the text, on the heap) and where the panic
/// is in the call's host calls; none when the host shows the panic. (A
/// panic in the hook isn't given to it again.)
fn panic_start(
    caller: &mut Caller<'_, HostState>,
    site: u32,
) -> wasmtime::Result<Option<(PanicHook, i64, usize)>> {
    let state = caller.data_mut();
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
    let hook = text.is_some().then(|| {
        caller
            .get_export(crate::PANIC_HOOK_EXPORT)
            .and_then(|e| e.into_func())
            .and_then(|f| f.typed::<i64, i32>(&*caller).ok())
    });
    let (Some(text), Some(Some(hook))) = (text, hook) else {
        // Shown by the host: with where it happened, if asked.
        if caller.data().backtraces {
            let trace = wasmtime::WasmBacktrace::force_capture(&*caller);
            let text = backtrace(&caller.data().panics, &trace);
            caller.data_mut().calls.push(HostCall::Backtrace(text));
        }
        return Ok(None);
    };
    let ptr = write_heap(caller, text.as_bytes())?;
    caller.data_mut().in_panic_hook = true;
    let arg = (ptr as u64 | (text.len() as u64) << 32) as i64;
    Ok(Some((hook, arg, at)))
}

/// `oxeon.panic`'s end, once the hook `panic_start` gave ran.
fn panic_end(
    caller: &mut Caller<'_, HostState>,
    ran: wasmtime::Result<i32>,
    at: usize,
) -> wasmtime::Result<()> {
    caller.data_mut().in_panic_hook = false;
    // (Right after the panic: what the hook logged comes after it.)
    if ran? == 1 {
        caller
            .data_mut()
            .calls
            .insert(at + 1, HostCall::PanicHooked);
    }
    Ok(())
}

/// `oxeon.catch`'s start: the closure's call (`oxeon_call`), and where
/// the call's host calls and saved log arguments were.
fn catch_start(
    caller: &mut Caller<'_, HostState>,
) -> wasmtime::Result<(ClosureCall, usize, usize)> {
    let call = caller
        .get_export("oxeon_call")
        .and_then(|e| e.into_func())
        .ok_or_else(|| wasmtime::Error::msg("the mod has no `oxeon_call`"))?
        .typed::<(u32, u32), ()>(&*caller)?;
    let state = caller.data();
    Ok((call, state.calls.len(), state.saved_log_args.len()))
}

/// Whether `e`, the failure of the closure `oxeon.catch` called, is
/// caught (`crate::catchable`).
fn caught(caller: &mut Caller<'_, HostState>, e: &wasmtime::Error, start: usize) -> bool {
    let fuel_left = caller
        .get_export(FUEL_GLOBAL)
        .and_then(|g| g.into_global())
        .and_then(|g| g.get(&mut *caller).i64());
    let unwinding = caller
        .get_export(crate::UNWINDING_GLOBAL)
        .and_then(|g| g.into_global())
        .and_then(|g| g.get(&mut *caller).i32())
        == Some(1);
    let trap = e.downcast_ref::<Trap>();
    crate::catchable(
        trap.is_some_and(panic_trap),
        trap == Some(&Trap::OutOfFuel) || fuel_left.is_some_and(|f| f < 0),
        unwinding,
        &caller.data().calls[start..],
    )
}

/// What runs the drops still to run in a caught closure's frames (a
/// trap's: a panic ran them already), if the module has it.
fn unwind_export(
    caller: &mut Caller<'_, HostState>,
) -> wasmtime::Result<Option<wasmtime::TypedFunc<(), ()>>> {
    caller
        .get_export(crate::UNWIND_EXPORT)
        .and_then(|e| e.into_func())
        .map(|unwind| unwind.typed::<(), ()>(&*caller))
        .transpose()
}

/// `oxeon.catch` caught `e`: what the closure logged and called is kept
/// as the panic's (`crate::Caught`), for `catch_unwind` to give back.
fn catch_end(caller: &mut Caller<'_, HostState>, e: &wasmtime::Error, start: usize, saved: usize) {
    let trap = e.downcast_ref::<Trap>();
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
}

/// An editor plugin's `oxeon.catch` (`catch_unwind`) and `oxeon.panic`
/// (its panic hook), in place of the blocking ones: the closure, and the
/// hook, run on a nested fiber that's awaited, so a wait on the machine in
/// them suspends the plugin's whole call, off the frame, as a wait outside
/// them does.
#[cfg(feature = "wasi")]
fn add_async_unwinding(linker: &mut Linker<HostState>) -> wasmtime::Result<()> {
    linker.func_wrap_async(
        "oxeon",
        "panic",
        |mut caller: Caller<'_, HostState>, (site,): (u32,)| {
            Box::new(async move {
                let Some((hook, text, at)) = panic_start(&mut caller, site)? else {
                    return Ok(());
                };
                let ran = hook.call_async(&mut caller, text).await;
                panic_end(&mut caller, ran, at)
            })
        },
    )?;
    linker.func_wrap_async(
        "oxeon",
        "catch",
        |mut caller: Caller<'_, HostState>, (slot, env): (u32, u32)| {
            Box::new(async move {
                let (call, start, saved) = catch_start(&mut caller)?;
                let Err(e) = call.call_async(&mut caller, (slot, env)).await else {
                    return Ok(1u32);
                };
                if !caught(&mut caller, &e, start) {
                    return Err(e);
                }
                if let Some(unwind) = unwind_export(&mut caller)? {
                    unwind.call_async(&mut caller, ()).await?;
                }
                catch_end(&mut caller, &e, start, saved);
                Ok(0)
            })
        },
    )?;
    Ok(())
}

/// Puts `bytes` on the calling mod's heap (growing its memory if needed),
/// as `format!`'s text goes: returns their address.
/// Calls back into the module from a host function: on an editor plugin's
/// fiber, where a blocking call is refused, through a nested fiber run to
/// its end (a wait on the machine in it holds the call, as in a program).
pub(crate) fn call_back<P, R>(
    caller: &mut Caller<'_, HostState>,
    func: &wasmtime::TypedFunc<P, R>,
    params: P,
) -> wasmtime::Result<R>
where
    P: wasmtime::WasmParams + Send + Sync,
    R: wasmtime::WasmResults + Send + Sync,
{
    #[cfg(feature = "wasi")]
    if caller.data().asynchronous {
        // (Blocking: its waits hold the frame, so they count against the
        // call's time limit, `PluginWaits::may_suspend`.)
        let plugin = caller.data().net.plugin.clone();
        if let Some(p) = &plugin {
            p.nest(true);
        }
        let call = func.call_async(&mut *caller, params);
        let result = crate::machine::block_on(Bounded::new(plugin.clone(), call));
        if let Some(p) = &plugin {
            p.nest(false);
        }
        return result;
    }
    func.call(&mut *caller, params)
}

fn write_heap(caller: &mut Caller<'_, HostState>, bytes: &[u8]) -> wasmtime::Result<u32> {
    // A module with the free-list allocator gives the block, so the text
    // can be freed with the rest.
    if let Some(alloc) = caller
        .get_export(crate::ALLOC_EXPORT)
        .and_then(|e| e.into_func())
    {
        let alloc = alloc.typed::<u32, u32>(&*caller)?;
        let ptr = call_back(caller, &alloc, bytes.len() as u32)?;
        let memory =
            GuestMemory::of(caller).ok_or_else(|| wasmtime::Error::msg("the mod has no memory"))?;
        if !memory.write(&mut *caller, ptr as usize, bytes) {
            return Err(wasmtime::Error::msg("a block outside the module's memory"));
        }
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
/// The mod's memory, for one call of a game's method: checked ranges,
/// and how many bytes were read (charged as fuel after the call).
struct MethodMemory<'c, 'h> {
    caller: &'c mut Caller<'h, HostState>,
    read: usize,
}

impl oxeon_host::Memory for MethodMemory<'_, '_> {
    fn read(&mut self, addr: u32, len: u32) -> Option<Vec<u8>> {
        let memory = GuestMemory::of(self.caller)?;
        let end = (addr as usize).checked_add(len as usize)?;
        if end > memory.size(&*self.caller) {
            return None;
        }
        let mut bytes = vec![0; len as usize];
        if !memory.read(&*self.caller, addr as usize, &mut bytes) {
            return None;
        }
        self.read = self.read.saturating_add(bytes.len());
        Some(bytes)
    }
    fn write(&mut self, addr: u32, bytes: &[u8]) -> bool {
        GuestMemory::of(self.caller)
            .is_some_and(|m| m.write(&mut *self.caller, addr as usize, bytes))
    }
}

pub(crate) fn copy_out(
    caller: &mut Caller<'_, HostState>,
    ptr: u32,
    len: u32,
) -> wasmtime::Result<Vec<u8>> {
    let memory =
        GuestMemory::of(caller).ok_or_else(|| wasmtime::Error::msg("the mod has no memory"))?;
    let mut bytes = vec![0; len as usize];
    if !memory.read(&*caller, ptr as usize, &mut bytes) {
        return Err(wasmtime::Error::msg("a value outside the mod's memory"));
    }
    Ok(bytes)
}

/// `oxeon.wait(addr, expected, timeout)`: waits while the `u32` at `addr`
/// is `expected`, until `oxeon.notify` wakes it or `timeout` nanoseconds
/// pass (negative: no limit). 0 woken, 1 not `expected`, 2 timed out.
fn wait(
    caller: &mut Caller<'_, HostState>,
    addr: u32,
    expected: u32,
    timeout: i64,
) -> wasmtime::Result<u32> {
    let memory =
        GuestMemory::of(caller).ok_or_else(|| wasmtime::Error::msg("the mod has no memory"))?;
    match memory {
        #[cfg(feature = "wasi")]
        GuestMemory::Shared(m) => {
            crate::threads::wait_shared(caller.data(), &m, addr, expected, timeout)
        }
        #[cfg(not(feature = "wasi"))]
        GuestMemory::Shared(_) => Err(wasmtime::Error::msg("a shared memory in a mod")),
        GuestMemory::Own(_) => {
            let mut word = [0; 4];
            if !memory.read(&*caller, addr as usize, &mut word) {
                return Err(wasmtime::Error::msg("a wait outside the memory"));
            }
            if u32::from_le_bytes(word) != expected {
                return Ok(1);
            }
            // With one thread, nothing else could change it.
            if timeout < 0 {
                return Err(wasmtime::Error::msg(crate::DEADLOCK));
            }
            // A program waits out its time; a mod's call doesn't wait.
            #[cfg(feature = "wasi")]
            if caller.data().wasi.is_some() {
                std::thread::sleep(std::time::Duration::from_nanos(timeout as u64));
            }
            Ok(2)
        }
    }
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
                component: component & !oxeon_host::JOINS_BUNDLE,
                bytes,
                joins: component & oxeon_host::JOINS_BUNDLE != 0,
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
        "trigger",
        |mut caller: Caller<'_, HostState>, ty: u32, ptr: u32, len: u32| -> wasmtime::Result<()> {
            record(&mut caller, len as usize)?;
            let bytes = copy_out(&mut caller, ptr, len)?;
            caller
                .data_mut()
                .calls
                .push(HostCall::Trigger { ty, bytes });
            Ok(())
        },
    )?;
    linker.func_wrap(
        "oxeon",
        "load_asset",
        |mut caller: Caller<'_, HostState>, ty: u32, ptr: u32, len: u32| -> wasmtime::Result<u64> {
            record(&mut caller, len as usize)?;
            let path = copy_out(&mut caller, ptr, len)?;
            let id = oxeon_host::asset_id(&path);
            caller
                .data_mut()
                .calls
                .push(HostCall::LoadAsset { ty, id, path });
            Ok(id)
        },
    )?;
    linker.func_wrap(
        "oxeon",
        "call_method",
        |mut caller: Caller<'_, HostState>,
         method: u32,
         args: u32,
         ret: u32|
         -> wasmtime::Result<u64> {
            charge(&mut caller, 0)?;
            // Taken out for the call: the game's code gets the mod's
            // memory, not the rest of the state.
            let Some(mut methods) = caller.data_mut().methods.take() else {
                return Err(wasmtime::Error::msg(
                    "the game's methods can't be called here (only from a system)",
                ));
            };
            let mut memory = MethodMemory {
                caller: &mut caller,
                read: 0,
            };
            let result = methods(method, &mut memory, args, ret);
            let read = memory.read;
            caller.data_mut().methods = Some(methods);
            let result = result.map_err(wasmtime::Error::msg)?;
            // What it read of the mod's memory costs fuel, as a copy does.
            charge(&mut caller, read)?;
            Ok(result)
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
        |mut caller: Caller<'_, HostState>, site: u32| -> wasmtime::Result<()> {
            let Some((hook, text, at)) = panic_start(&mut caller, site)? else {
                return Ok(());
            };
            let ran = call_back(&mut caller, &hook, text);
            panic_end(&mut caller, ran, at)
        },
    )?;
    linker.func_wrap(
        "oxeon",
        "catch",
        |mut caller: Caller<'_, HostState>, slot: u32, env: u32| -> wasmtime::Result<u32> {
            let (call, start, saved) = catch_start(&mut caller)?;
            let Err(e) = call_back(&mut caller, &call, (slot, env)) else {
                return Ok(1);
            };
            if !caught(&mut caller, &e, start) {
                return Err(e);
            }
            if let Some(unwind) = unwind_export(&mut caller)? {
                call_back(&mut caller, &unwind, ())?;
            }
            catch_end(&mut caller, &e, start, saved);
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
    linker.func_wrap("oxeon", "abort", |mut caller: Caller<'_, HostState>| {
        caller.data_mut().calls.push(HostCall::Abort);
    })?;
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
        "wait",
        |mut caller: Caller<'_, HostState>,
         addr: u32,
         expected: u32,
         timeout: i64|
         -> wasmtime::Result<u32> { wait(&mut caller, addr, expected, timeout) },
    )?;
    linker.func_wrap(
        "oxeon",
        "notify",
        |mut caller: Caller<'_, HostState>, addr: u32, count: u32| -> wasmtime::Result<u32> {
            match GuestMemory::of(&mut caller) {
                Some(GuestMemory::Shared(m)) => Ok(m.atomic_notify(u64::from(addr), count)?),
                _ => Ok(0),
            }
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
    linker.func_wrap(
        "oxeon",
        "observe",
        |mut caller: Caller<'_, HostState>,
         entity: u64,
         observer: u32,
         ptr: u32,
         len: u32|
         -> wasmtime::Result<()> {
            record(&mut caller, len as usize)?;
            let captures = copy_out(&mut caller, ptr, len)?;
            caller.data_mut().calls.push(HostCall::Observe {
                entity,
                observer,
                captures,
                relocs: Vec::new(),
                arcs: Vec::new(),
            });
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
