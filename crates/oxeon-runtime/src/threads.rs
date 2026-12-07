//! A program's threads (`std::thread`): one memory they share, and an
//! instance of the module for each, on a thread of the host's own, so they
//! stay in the program's sandbox. Nothing here is a mod's: a mod can't
//! import `oxeon_thread`.
//!
//! What the threads share, besides the memory:
//!
//! - **WASI's context** (files, the clocks, arguments): one, behind a lock
//!   the instance takes when it calls a WASI function and gives back when
//!   the function returns (a [`Store::call_hook`]). WASI's functions don't
//!   wait long while they hold it, except reading the input: a thread
//!   waiting on `stdin` holds up the others' file calls.
//! - **The connections** ([`crate::net::NetState`]): a table behind a lock
//!   that isn't held while a connection is read or written.
//! - **The fuel**: a pool the program's budget starts in. An instance takes
//!   a chunk at a time (`oxeon.refuel`, when its count runs out), and the
//!   program runs out when the pool does. A chunk is a 256th of the budget
//!   (at most [`CHUNK`]), so what threads hold and haven't used is a small
//!   part of it.
//! - **The log**: what the threads print goes to one sink, a line at a time.
//!
//! A thread that ends in a way Rust aborts on (out of fuel or memory, a
//! stack overflow; a panic is caught in it, as Rust's are) ends the program,
//! and so does a deadlock: every thread waiting (`oxeon.wait`, without a
//! time limit) with none woken between two looks, [`WATCHDOG`] apart.

use std::cell::UnsafeCell;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use wasmtime::{Caller, Engine, Linker, Module, SharedMemory, Store, Val};

use crate::native::{HostState, ModInstance};
use crate::{FUEL_GLOBAL, HostCall, RuntimeError, STACK_GLOBAL, Value};

/// The most fuel an instance takes from the pool at a time.
pub(crate) const CHUNK: u64 = 1 << 20;

/// The fuel an instance takes from the pool at a time, for a budget.
fn chunk(budget: u64) -> u64 {
    (budget / 256).clamp(1 << 12, CHUNK)
}

/// How often the deadlock check looks.
const WATCHDOG: Duration = Duration::from_millis(100);

/// The exported global that is the lowest address a thread's stack may
/// reach.
const STACK_LIMIT_GLOBAL: &str = "oxeon_stack_limit";

/// What the program does when one of its threads fails in a way that ends
/// it: given the failure and what the thread recorded (its panic's message),
/// it reports it, and ends the process.
pub type ThreadFailure = Arc<dyn Fn(RuntimeError, Vec<HostCall>) + Send + Sync>;

/// The default [`ThreadFailure`]: ends the process with `exit`'s status,
/// or says what happened and ends it as a Rust program that aborts does
/// (with 101, Oxeon's failure status).
fn default_failure() -> ThreadFailure {
    Arc::new(|error, _| {
        use std::io::Write;
        let _ = std::io::stdout().flush();
        if let RuntimeError::Exit(code) = error {
            std::process::exit(code);
        }
        if let RuntimeError::Aborted = error {
            crate::restore_terminal();
            std::process::abort();
        }
        eprintln!("error: {error}");
        std::process::exit(101)
    })
}

/// WASI's context, which a program's threads share.
pub(crate) struct SharedWasi {
    /// Whether an instance holds it.
    held: Mutex<bool>,
    freed: Condvar,
    ctx: UnsafeCell<wasmtime_wasi::p1::WasiP1Ctx>,
}

// SAFETY: `ctx` is reached only by the instance that holds `held` (see
// `Wasi::ctx`), one at a time.
unsafe impl Sync for SharedWasi {}

/// An instance's WASI context: its own, or the one its program's threads
/// share, and whether it holds that one now.
pub(crate) enum Wasi {
    Own(Box<wasmtime_wasi::p1::WasiP1Ctx>),
    Shared { wasi: Arc<SharedWasi>, held: bool },
}

impl Wasi {
    /// The context, for a WASI function: a shared one is locked until the
    /// function returns ([`Wasi::release`], from the store's call hook).
    pub(crate) fn ctx(&mut self) -> &mut wasmtime_wasi::p1::WasiP1Ctx {
        match self {
            Wasi::Own(ctx) => ctx,
            Wasi::Shared { wasi, held } => {
                if !*held {
                    let mut taken = wasi.held.lock().unwrap_or_else(|e| e.into_inner());
                    while *taken {
                        taken = wasi.freed.wait(taken).unwrap_or_else(|e| e.into_inner());
                    }
                    *taken = true;
                    *held = true;
                }
                // SAFETY: this instance holds the lock, so no other one
                // uses the context until it's released.
                unsafe { &mut *wasi.ctx.get() }
            }
        }
    }

    /// Gives a shared context back, if this instance holds it.
    pub(crate) fn release(&mut self) {
        if let Wasi::Shared { wasi, held } = self
            && *held
        {
            *held = false;
            *wasi.held.lock().unwrap_or_else(|e| e.into_inner()) = false;
            wasi.freed.notify_one();
        }
    }

    /// A context the program's threads will share.
    pub(crate) fn shared(ctx: wasmtime_wasi::p1::WasiP1Ctx) -> Wasi {
        Wasi::Shared {
            wasi: Arc::new(SharedWasi {
                held: Mutex::new(false),
                freed: Condvar::new(),
                ctx: UnsafeCell::new(ctx),
            }),
            held: false,
        }
    }

    /// The shared context, for another thread's instance.
    pub(crate) fn shared_ctx(&self) -> Option<Arc<SharedWasi>> {
        match self {
            Wasi::Shared { wasi, .. } => Some(wasi.clone()),
            Wasi::Own(_) => None,
        }
    }
}

/// What a program's threads share.
pub(crate) struct ThreadShared {
    engine: Engine,
    module: Module,
    /// The host's functions, WASI's and the network's, which each thread's
    /// instance links, with the memory.
    linker: Linker<HostState>,
    pub(crate) memory: SharedMemory,
    /// WASI's context, shared.
    wasi: Arc<SharedWasi>,
    net: crate::net::NetState,
    format_sites: Arc<Vec<Vec<oxeon_syntax::format::Piece>>>,
    panics: Arc<crate::Panics>,
    /// Where every thread's log goes, once the host says.
    pub(crate) log: Arc<Mutex<Option<crate::LogSink>>>,
    random_seed: Option<u64>,
    config: crate::RuntimeConfig,
    /// The program's fuel not yet handed out.
    fuel: AtomicU64,
    /// Wasmtime's own fuel for each instance, a backstop.
    backstop: u64,
    /// The most threads besides `main` that may run at once.
    limit: usize,
    /// How many do.
    spawned: Mutex<usize>,
    ended: Condvar,
    /// Whether a second thread was ever started.
    started: AtomicBool,
    next_id: AtomicU64,
    /// Every thread running, `main`'s too; how many wait without a time
    /// limit; how many waits have ended. For the deadlock check.
    running: AtomicUsize,
    blocked: AtomicUsize,
    wakes: AtomicU64,
    watching: AtomicBool,
    pub(crate) failure: Mutex<ThreadFailure>,
}

/// An instance's part in its program's threads: what they share, and
/// what `oxeon_thread.current` gives in it.
pub(crate) struct ThreadState {
    pub(crate) shared: Arc<ThreadShared>,
    block: u32,
}

/// The parts of a program [`ThreadShared::start`] takes.
pub(crate) struct Parts {
    pub(crate) engine: Engine,
    pub(crate) module: Module,
    pub(crate) linker: Linker<HostState>,
    pub(crate) memory: SharedMemory,
    pub(crate) wasi: Arc<SharedWasi>,
    pub(crate) net: crate::net::NetState,
    pub(crate) format_sites: Arc<Vec<Vec<oxeon_syntax::format::Piece>>>,
    pub(crate) panics: Arc<crate::Panics>,
    pub(crate) config: crate::RuntimeConfig,
    pub(crate) backstop: u64,
    pub(crate) limit: usize,
}

impl ThreadShared {
    pub(crate) fn start(parts: Parts) -> ThreadState {
        let fuel = parts.config.fuel_per_instance;
        ThreadState {
            shared: Arc::new(ThreadShared {
                engine: parts.engine,
                module: parts.module,
                linker: parts.linker,
                memory: parts.memory,
                wasi: parts.wasi,
                net: parts.net,
                format_sites: parts.format_sites,
                panics: parts.panics,
                log: Arc::new(Mutex::new(None)),
                random_seed: parts.config.random_seed,
                config: parts.config,
                fuel: AtomicU64::new(fuel),
                backstop: parts.backstop,
                limit: parts.limit,
                spawned: Mutex::new(0),
                ended: Condvar::new(),
                started: AtomicBool::new(false),
                next_id: AtomicU64::new(2),
                running: AtomicUsize::new(1),
                blocked: AtomicUsize::new(0),
                wakes: AtomicU64::new(0),
                watching: AtomicBool::new(false),
                failure: Mutex::new(default_failure()),
            }),
            block: 0,
        }
    }

    /// Sets the pool to `fuel`, less the first chunk, which it returns
    /// (for `main`'s instance).
    pub(crate) fn refill(&self, fuel: u64) -> u64 {
        let first = fuel.min(chunk(self.config.fuel_per_instance));
        self.fuel.store(fuel - first, Ordering::SeqCst);
        first
    }

    /// The fuel not yet handed out.
    pub(crate) fn pool(&self) -> u64 {
        self.fuel.load(Ordering::SeqCst)
    }

    /// A chunk of the pool's fuel (what's left, if less); 0 when it's empty.
    pub(crate) fn take_fuel(&self) -> u64 {
        let chunk = chunk(self.config.fuel_per_instance);
        let mut left = self.fuel.load(Ordering::SeqCst);
        loop {
            let take = left.min(chunk);
            if take == 0 {
                return 0;
            }
            match self
                .fuel
                .compare_exchange(left, left - take, Ordering::SeqCst, Ordering::SeqCst)
            {
                Ok(_) => return take,
                Err(now) => left = now,
            }
        }
    }

    /// A place for one more thread, if the limit allows (waiting a little
    /// for one that's ending).
    fn reserve(&self) -> bool {
        let mut spawned = self.spawned.lock().unwrap_or_else(|e| e.into_inner());
        let deadline = std::time::Instant::now() + Duration::from_millis(100);
        while *spawned >= self.limit {
            let now = std::time::Instant::now();
            if now >= deadline {
                return false;
            }
            spawned = self
                .ended
                .wait_timeout(spawned, deadline - now)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
        *spawned += 1;
        true
    }

    /// A thread ended (or didn't start): its place is free.
    fn unreserve(&self) {
        *self.spawned.lock().unwrap_or_else(|e| e.into_inner()) -= 1;
        self.ended.notify_all();
    }

    /// An instance for a new thread, whose `oxeon_thread.current` is
    /// `block`.
    fn instance(self: &Arc<Self>, block: u32) -> Result<ModInstance, RuntimeError> {
        let instantiate = |e: wasmtime::Error| RuntimeError::Instantiate(format!("{e:#}"));
        let log = self.log.lock().unwrap_or_else(|e| e.into_inner()).is_some();
        let state = HostState::for_thread(
            ThreadState {
                shared: self.clone(),
                block,
            },
            Some(Wasi::Shared {
                wasi: self.wasi.clone(),
                held: false,
            }),
            self.net.clone(),
            self.format_sites.clone(),
            self.panics.clone(),
            crate::Rng::new(self.random_seed),
            log.then(|| forward(self.log.clone())),
            &self.config,
        );
        let mut store = Store::new(&self.engine, state);
        store.set_fuel(self.backstop).map_err(instantiate)?;
        hook(&mut store);
        let mut linker = self.linker.clone();
        linker
            .define(&store, "env", "memory", self.memory.clone())
            .map_err(instantiate)?;
        let instance = linker
            .instantiate(&mut store, &self.module)
            .map_err(instantiate)?;
        let mut instance =
            ModInstance::from_parts(store, instance, self.config.fuel_per_instance, None);
        let fuel = self.take_fuel();
        instance.set_global_i64(FUEL_GLOBAL, fuel as i64);
        Ok(instance)
    }

    /// Starts the deadlock check, once.
    pub(crate) fn watch(self: &Arc<Self>) {
        if self.watching.swap(true, Ordering::SeqCst) {
            return;
        }
        let shared = Arc::downgrade(self);
        let _ = std::thread::Builder::new()
            .name("oxeon-deadlocks".to_owned())
            .spawn(move || {
                // How many waits had ended when every thread was last seen
                // waiting.
                let mut seen: Option<u64> = None;
                loop {
                    std::thread::sleep(WATCHDOG);
                    let Some(shared) = shared.upgrade() else {
                        return;
                    };
                    let running = shared.running.load(Ordering::SeqCst);
                    let all = running > 0 && shared.blocked.load(Ordering::SeqCst) >= running;
                    let wakes = shared.wakes.load(Ordering::SeqCst);
                    if all && seen == Some(wakes) {
                        shared.fail(RuntimeError::Trap(DEADLOCK.to_owned()), Vec::new());
                        return;
                    }
                    seen = all.then_some(wakes);
                }
            });
    }

    /// A thread failed in a way that ends the program.
    fn fail(&self, error: RuntimeError, calls: Vec<HostCall>) {
        let failure = self
            .failure
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        failure(error, calls);
    }
}

/// What a deadlock says.
pub(crate) const DEADLOCK: &str =
    "deadlock: every thread is waiting for another, so none can go on";

/// A log sink that sends to the program's.
pub(crate) fn forward(log: Arc<Mutex<Option<crate::LogSink>>>) -> crate::LogSink {
    Box::new(move |site, args| {
        if let Some(sink) = log.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            sink(site, args);
        }
    })
}

/// Gives the shared WASI context back each time a host function returns.
pub(crate) fn hook(store: &mut Store<HostState>) {
    store.call_hook(|mut state, hook| {
        if matches!(hook, wasmtime::CallHook::ReturningFromHost) {
            state.data_mut().release_wasi();
        }
        Ok(())
    });
}

/// A thread's life: its instance calls the closure at `slot` with `env`,
/// on the stack at `stack_at`, then gives the stack back.
fn run(shared: Arc<ThreadShared>, slot: u32, env: u32, stack_at: u32, stack: u32, block: u32) {
    let result = (|| {
        let mut instance = shared.instance(block).map_err(|e| (e, Vec::new()))?;
        instance.set_global_i32(STACK_GLOBAL, (stack_at + stack) as i32);
        instance.set_global_i32(STACK_LIMIT_GLOBAL, stack_at as i32);
        let called = instance.call(
            "oxeon_call",
            &[Value::I32(slot as i32), Value::I32(env as i32)],
        );
        let calls = instance.take_host_calls();
        if called.is_ok() {
            // Its fuel back to the pool, and its stack to the heap.
            let left = instance.fuel_count();
            shared.fuel.fetch_add(left, Ordering::SeqCst);
            let _ = instance.call(
                "oxeon_free",
                &[
                    Value::I32(stack_at as i32),
                    Value::I32(stack as i32),
                    Value::I32(1),
                ],
            );
        }
        called.map(|_| ()).map_err(|e| (e, calls))
    })();
    shared.running.fetch_sub(1, Ordering::SeqCst);
    shared.unreserve();
    if let Err((error, calls)) = result {
        shared.fail(error, calls);
    }
}

// WASI's error numbers.
const EAGAIN: i32 = 6;
const ENOTSUP: i32 = 58;

/// The smallest stack a thread gets.
const MIN_STACK: u32 = 16 << 10;

/// The functions of `oxeon_thread`, and `oxeon.refuel` and
/// `oxeon.stack_overflow`, added to a program's linker.
pub(crate) fn add_to_linker(linker: &mut Linker<HostState>) -> wasmtime::Result<()> {
    let m = crate::THREAD_MODULE;
    linker.func_wrap(m, "current", |caller: Caller<'_, HostState>| -> u32 {
        caller.data().thread.as_ref().map_or(0, |t| t.block)
    })?;
    linker.func_wrap(m, "next_id", |caller: Caller<'_, HostState>| -> u64 {
        caller
            .data()
            .thread
            .as_ref()
            .map_or(2, |t| t.shared.next_id.fetch_add(1, Ordering::SeqCst))
    })?;
    // `spawn(slot, env, stack, block)`: a thread that calls the closure at
    // table slot `slot` with `env`, on a stack of `stack` bytes; `block` is
    // what `current` gives in it. 0, or an error number.
    linker.func_wrap(
        m,
        "spawn",
        |mut caller: Caller<'_, HostState>,
         slot: u32,
         env: u32,
         stack: u32,
         block: u32|
         -> wasmtime::Result<i32> {
            let Some(shared) = caller.data().thread.as_ref().map(|t| t.shared.clone()) else {
                return Ok(ENOTSUP);
            };
            if !shared.reserve() {
                return Ok(EAGAIN);
            }
            // From the second thread on, the allocator takes its lock.
            if !shared.started.swap(true, Ordering::SeqCst)
                && let Some(on) = caller
                    .get_export("oxeon_threads_on")
                    .and_then(|e| e.into_func())
            {
                on.typed::<(), ()>(&caller)?.call(&mut caller, ())?;
            }
            let stack = stack.max(MIN_STACK).next_multiple_of(16);
            let alloc = caller
                .get_export(crate::ALLOC_EXPORT)
                .and_then(|e| e.into_func())
                .ok_or_else(|| wasmtime::Error::msg("the program has no `oxeon_alloc`"))?
                .typed::<u32, u32>(&caller)?;
            let stack_at = alloc.call(&mut caller, stack)?;
            shared.running.fetch_add(1, Ordering::SeqCst);
            let theirs = shared.clone();
            let started = std::thread::Builder::new()
                .name("oxeon-thread".to_owned())
                .spawn(move || run(theirs, slot, env, stack_at, stack, block));
            if started.is_err() {
                shared.running.fetch_sub(1, Ordering::SeqCst);
                shared.unreserve();
                if let Some(free) = caller.get_export("oxeon_free").and_then(|e| e.into_func()) {
                    free.typed::<(u32, u32, u32), ()>(&caller)?
                        .call(&mut caller, (stack_at, stack, 1))?;
                }
                return Ok(EAGAIN);
            }
            Ok(0)
        },
    )?;
    // More fuel from the pool, for an instance whose count ran out.
    linker.func_wrap(
        "oxeon",
        "refuel",
        |mut caller: Caller<'_, HostState>| -> wasmtime::Result<()> {
            let more = caller
                .data()
                .thread
                .as_ref()
                .map_or(0, |t| t.shared.take_fuel());
            if more == 0 {
                return Err(crate::native::out_of_fuel());
            }
            let fuel = caller
                .get_export(FUEL_GLOBAL)
                .and_then(|e| e.into_global())
                .ok_or_else(|| wasmtime::Error::msg("the program has no fuel count"))?;
            let now = fuel.get(&mut caller).i64().unwrap_or(0);
            fuel.set(&mut caller, Val::I64(now.saturating_add(more as i64)))?;
            Ok(())
        },
    )?;
    linker.func_wrap(
        "oxeon",
        "stack_overflow",
        |_caller: Caller<'_, HostState>| -> wasmtime::Result<()> {
            Err(wasmtime::Error::msg(crate::STACK_OVERFLOW))
        },
    )?;
    Ok(())
}

/// `oxeon.wait` on a shared memory: Wasm's `memory.atomic.wait32`, counted
/// for the deadlock check.
pub(crate) fn wait_shared(
    state: &HostState,
    memory: &SharedMemory,
    addr: u32,
    expected: u32,
    timeout: i64,
) -> wasmtime::Result<u32> {
    let shared = state.thread.as_ref().map(|t| t.shared.clone());
    let untimed = timeout < 0;
    if untimed && let Some(s) = &shared {
        s.blocked.fetch_add(1, Ordering::SeqCst);
    }
    let result = memory.atomic_wait32(
        u64::from(addr),
        expected,
        (!untimed).then(|| Duration::from_nanos(timeout as u64)),
    );
    if let Some(s) = &shared {
        if untimed {
            s.blocked.fetch_sub(1, Ordering::SeqCst);
        }
        s.wakes.fetch_add(1, Ordering::SeqCst);
    }
    Ok(match result? {
        wasmtime::WaitResult::Ok => 0,
        wasmtime::WaitResult::Mismatch => 1,
        wasmtime::WaitResult::TimedOut => 2,
    })
}
