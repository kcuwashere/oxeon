# Threads: plan

How Oxeon code comes to run on more than one thread. Mods get there by running their systems in parallel inside Bevy's scheduler, and standalone programs through `std::thread`, as in Rust. This is a plan; the roadmap tracks it as M7. Steps 1 and 2 for mods are built, and so are step 4, `Send` and `Sync`, step 5, what code generation needs, and step 6, threads and `std::sync`.

## Where things stood

Before step 1 (0.0.10):

- **Mods run one system at a time.**
  - Every mod's systems run from one exclusive Bevy system (`run_mods` in `crates/oxeon/src/lib.rs`) that holds `&mut World`.
  - Mods never run in parallel with each other or with the game. While they run, nothing else does.
- **How a call works.** A system call (`bridge::run_system`):
  - copies its parameters' data out of the world into the mod's memory through reflection;
  - runs;
  - checks everything it changed and every command it gave;
  - only then applies them all.
  - So a failed call changes nothing (0.0.10). A failure also ends the mod's frame, and the `ModFailurePolicy` decides what happens next: panic the game, or disable the system or the mod.
- **Order.** A mod's systems run in the order its `add_systems` calls give (`chain`, `before`, `after`). Code generation turns that into one total order (`system_order` in `oxeon-codegen`): systems with no order between them run in the order they're added.
- **An instance keeps nothing between calls.**
  - Each mod is one Wasmtime instance.
  - A call gets fresh fuel and a fresh heap (the host resets `oxeon_heap`).
  - Mod state lives in components and resources, not in the instance.
  - So any instance of a mod's module can run any of its calls, and a mod's parallelism needs no shared memory.
- **Programs are one instance on one thread.** This covers `oxeon run` and executables from `oxeon build`.
- **Code generation targets single-threaded WebAssembly:** an unshared memory, and a shadow-stack pointer and a bump heap in globals.

## Principles

1. **Bevy's rules for mods.** A mod system is a Bevy system:
   - It runs in parallel with every system whose data it doesn't conflict with: the game's, other mods', and its own mod's.
   - Systems with no order between them may run in either order, as in Bevy. This replaces 0.0.10's "in the order they're added".
2. **A failed call still changes nothing**, and the failure policy keeps its meaning.
3. **Rust's APIs.** Programs use `std::thread` and `std::sync`, and mods use `par_iter`, as Rust and Bevy code does, so the code stays valid Rust.
4. **Data races are compile errors**, through `Send` and `Sync`, as in Rust.
5. **The sandbox can't widen.**
   - Threads are a capability for programs.
   - A mod never has a thread that outlives its call.
   - Fuel and memory limits hold across threads.
6. **One thread still works.**
   - In the browser, Bevy runs systems one at a time, and mods do too.
   - `par_iter` gives the same results on one thread as on many.

## Mods: parallel systems

### Step 1: mod systems as Bevy systems (done)

Each system a mod's `plugin` adds becomes a Bevy system, built at runtime with Bevy's system builders, in the schedule its `add_systems` call names (`Update`, `PostUpdate`, `FixedUpdate`, ...).

- **Parameters become access the scheduler sees.**
  - A `Query` becomes a dynamic query (`QueryBuilder` with each component's id, `ref_id`/`mut_id`, `with_id`/`without_id`) over `FilteredEntityMut`. Reflection reads and writes through it, as it does through `EntityRef` today.
  - `Res`/`ResMut` are queries for the resource's entity: in Bevy 0.20, a resource is a component on its own entity. This holds for the game's resources and the mod's own.
  - `Res<Time>` is `Res<Time>`. `Changed`/`Added` compare with the system's own ticks (`SystemChangeTick`).
- **Writes are immediate; commands come at the sync point, all together or not at all.**
  - While a Bevy system runs, it alone has the components it writes, and no entity can be spawned or despawned. So a write that was checked when the call returned can't fail, and it's applied at once, as a Rust system's would be.
  - Commands and the messages a mod sends are checked then too, and queued as one Bevy command.
  - At the next sync point, that command checks them again (an entity may be gone by then) and applies them all, or none. A failure there is reported like any other, with the policy's action.
- **Failures:**
  - **Panic.** The system panics, with the `ModPanic` payload. Bevy's executor carries it out of `app.update()`, as it carries a Rust system's panic.
  - **Disabling.** A mod's disabled state and its failures are shared by its systems (atomics, and a lock for the list). A system that finds its mod disabled, or itself disabled, returns at once.
  - **Ending the mod's frame.** After a failure, the mod's systems that haven't started yet this frame don't run. One already running in parallel finishes: nothing ordered it after the failed one.
- **Instances: a pool per mod.**
  - Two systems of one mod can run at once, so each call takes a free instance from its mod's pool and gives it back after.
  - The pool makes a new instance when none is free.
  - No call depends on which instance it gets.
- **Where they go.**
  - Every mod system is in the `ModSystems` set of its schedule, so a game orders mods as a whole: `app.configure_sets(Update, ModSystems.after(Movement))`.
  - Each mod also has its own set, used to remove it.
  - Code generation gives the host each system's ordering constraints (the `chain`, `before` and `after` pairs) instead of a total order, and Bevy orders them.
- **Loading, reloading and `Startup`.**
  - Loading, compiling and running `plugin` move to the `First` schedule, as exclusive systems: they change `Update` and the other schedules while those aren't running.
  - A reload removes the old version's systems (`remove_systems_in_set`) and adds the new ones.
  - A mod's `Startup` systems run once, there, when it loads, before its first `Update`, since the app's own `Startup` has already run.
- **Warnings.** The compiler warns about two systems of a mod whose data conflicts and that have no order between them ("may run in either order"), as Bevy's ambiguity detection does for a game.

### Step 2: per-frame budgets (done)

- **Fuel per frame per mod** (`OxeonPlugin::fuel_per_frame`, 100 million by default). Each call keeps its own budget. On top of it, a call draws its fuel from the mod's budget for the frame and gives back what it didn't use, so a mod with many systems can't take more of a frame than one with few.
- **Wall-clock limit** (`RuntimeConfig::call_time_limit`, off by default, native only). Wasmtime's epoch interruption stops a call that takes too long, however it spends its fuel. A host thread advances the epoch every 10 ms, only while a limit is set.

### Step 3: parallel queries

`query.par_iter_mut().for_each(|(mut hp, regen)| ..)`, as in Bevy.

- **How it runs.** The host splits the rows into batches and runs the closure on several of the mod's instances at once. Each instance gets a copy of the call's memory, so what the closure captures by reference reads the same. Code generation exports the closure's body as a function that takes a batch.
- **Same results on any number of threads.** Batches have a fixed size, whatever the thread count.
- **What the closure may do.**
  - The closure is `Fn + Send + Sync`, as Bevy requires. It can't write to what it captured, only to its own row.
  - Commands it gives are applied in row order.
- **Limits.** `RuntimeConfig::threads` caps the threads a call may use (Bevy's compute pool by default, 1 in the browser).

### What stays the same

- **Determinism.** The deterministic profile (planned) runs systems through Bevy's single-threaded executor, in a fixed order.
- **The browser.** Bevy on `wasm32-unknown-unknown` runs one system at a time, so mods do too, with the same code.

## Standalone programs: `std::thread`

Programs get Rust's threads: `std::thread::spawn`, `JoinHandle`, `std::thread::scope`, and `std::sync` (`Arc`, `Mutex`, `RwLock`, `Condvar`, `Once`/`OnceLock`, `Barrier`, atomics, `mpsc` channels).

### The model: shared memory, one instance per thread

This is WebAssembly's threads proposal (shared memories and atomics). Wasmtime supports it, and so do browsers. Spawning is the host's job: Wasmtime leaves it to the embedder, and Oxeon does it itself instead of through `wasi-threads`, to keep it under the sandbox.

- **One memory.** The program's linear memory is shared (`(memory 1 N shared)`, with a maximum, as shared memories need).
- **An instance per thread.** Each thread is its own instance of the module, importing that one memory. Globals aren't shared, so each thread has its own stack pointer and its own fuel.
- **Spawning.** `thread::spawn` is a host call (`oxeon.spawn`):
  - The host makes an instance on a new OS thread.
  - It gives that thread a stack region.
  - It calls an exported trampoline with the closure, boxed in the shared heap as a `Box<dyn FnOnce() -> T + Send>`.
- **Panics.**
  - A panic on a thread becomes `Err` from `join`, as in Rust, through the same machinery as `catch_unwind`.
  - A trap that isn't a panic (out of fuel or memory) ends the program.
- **Ending.** When `main` returns, the host stops the other threads, as a process exit does in Rust.

### What the compiler needs

1. **Shared memory and atomics in code generation:**
   - a shared memory;
   - `memory.atomic.*`, `i32.atomic.rmw.*` and `atomic.fence` for `std::sync::atomic`;
   - a stack per thread, set by the trampoline.
   - Done, as `CodegenOptions::threads` (`crates/oxeon-codegen/src/threads.rs`), which nothing turns on yet: step 6's runtime will, for a program that spawns, so programs that don't are unchanged.
     - The memory is imported shared (`env.memory`) and exported again for WASI. String literals are a passive segment that `oxeon_init` copies in once, since every instance would otherwise write them again over the running program's memory.
     - What every thread must see moves from globals into memory, after the literals: the heap's top, the allocator's lock, and its 32 free lists. The allocator is always the free-list one, as two functions (`alloc`, `free`) instead of code inlined at each use: modules come out 5 to 15% smaller (the reference programs). The lock is a futex-style one (compare-exchange, then `memory.atomic.wait32`), taken only once `oxeon_threads_on` says a second thread was started: an allocation and free cost 14.3 ns where the inlined allocator's cost 12.1 ns, and 31.6 ns with the lock taken. Per-thread caches of free blocks would save the lock, but grow without end when one thread allocates what another frees (a channel), so they wait for a measured need.
     - A frame that goes below `oxeon_stack_limit` (a global per instance, which the host sets for each thread's stack) calls `oxeon.stack_overflow`; a function out of fuel calls `oxeon.refuel`, so threads can draw from one budget.
     - `std::sync::atomic`'s types are `__atomic_*` intrinsics over an address: `i32`/`i64.atomic.*` instructions in this mode, and plain loads and stores otherwise (mods, the browser, programs without threads), where nothing else could see the difference. Every `Ordering` is sequentially consistent, which is what WebAssembly has.
2. **An allocator that frees.** The per-call arena works for systems and for one call of `main`. Threads that run for a long time, and data they share, need memory that's freed when it's dropped:
   - drop elaboration (M2), then a thread-safe free-list allocator;
   - mods keep the arena.
3. **`Send` and `Sync`:**
   - auto traits, computed from a type's fields, with Rust's rules (`Rc` and `&Cell` aren't `Send`; raw pointers are neither);
   - required by `spawn`, `scope`'s `spawn`, and `par_iter`'s closure.
   - Done: `Send` and `Sync` are lang items in `core`, and the checker works them out (`check/traits.rs`, `auto_trait_culprit`). An impl for the type decides first: a negative one (`impl<T> !Send for Rc<T>`, in the library) or an `unsafe impl` whose bounds it must meet. Otherwise the type's fields and its type arguments decide: the library's collections hold their elements by address, so their arguments stand for what they own. Closures go by their captures, `dyn` types by the `+ Send` they list (kept beside the trait, and ignored by type equality, as an upcast drops them). The error names the type inside that isn't, as rustc's does.
   - Done (`crates/oxeon-runtime/src/threads.rs`). A module that calls `oxeon_thread.spawn` is compiled again for threads, so others are unchanged. The host makes the shared memory and runs each thread as an instance of the module on an OS thread of its own; `spawn` takes the thread's stack from the program's heap and the closure's address, which the library put on the heap. What the threads share:
     - WASI's context, behind a lock the instance takes in `add_to_linker_sync`'s closure and gives back when the function returns (a `Store::call_hook`); WASI's functions return at once, but reading `stdin` holds the lock while it waits, so a thread reading input holds up the others' file calls (a shadowed `fd_read` would lift that);
     - the connections: a table behind a lock that's only held to find a socket;
     - the fuel: a pool that instances take a 256th of the budget from at a time (`oxeon.refuel`), and give back what's left when they end;
     - the log sink, a message at a time.
   - `oxeon.wait` and `oxeon.notify` are host functions (on the memory's `atomic_wait32`/`atomic_notify`), so the host knows which threads wait: a check every 100 ms ends the program when every thread waits without a time limit and none was woken since the last look. Without threads, a wait without a limit is a deadlock at once (a `Mutex` locked twice).
   - Each thread costs its stack (1 MiB by default) and an instance; a spawn and join takes about 57 µs (rustc's build: 20 µs), an uncontended `lock` and unlock 62 ns (7.9 ns), and four threads contending for one `Mutex` 230 ns per lock (65 ns).
4. **The `std::sync` types,** written in Oxeon on atomics:
   - Done (`library/std/std.ox`'s `sync`). `Mutex` spins 100 times before it sleeps, as Rust's does; `Condvar` counts its waiters, so a notification with none asks nothing of the host. A channel is a `Mutex<VecDeque>` with two `Condvar`s: a value streamed from one thread to another costs about 540 ns (rustc's build: 35 ns), a round trip through two channels 3.5 µs (2.3 to 3.8 µs).
   - `Mutex`, `RwLock` and `Condvar` on `memory.atomic.wait32`/`notify`, with poisoning as in Rust;
   - `Arc` on atomic reference counts;
   - channels on a locked queue.

### Sandbox

- **A `threads` capability**, off by default, with a limit: `[sandbox] threads = 8`. `oxeon run --allow threads` turns it on.
- **Mods** get scoped parallelism only (`par_iter`, and later `thread::scope`), since a mod's threads must end within its call. `thread::spawn` in a mod is a compile error, like the operating-system parts of `std`.
- **Fuel.** Threads draw from the program's budget, so spawning doesn't multiply it.
- **Memory.** The limit covers the shared memory once.
- **Deadlocks.** When every thread is waiting on another, the program ends with an error that says so, instead of hanging.

### The browser

- **Real threads.** Threads need Web Workers sharing a `SharedArrayBuffer`, and that needs the page to be cross-origin isolated (the `Cross-Origin-Opener-Policy` and `Cross-Origin-Embedder-Policy` headers). The playground and the book's runners would set them.
- **Without them,** `par_iter` runs on one thread with the same results. A program that spawns threads is refused with an error that says why.

## Order

1. Mod systems as Bevy systems (done):
   - their parameters as dynamic access;
   - writes applied at once, and commands as one command at the sync point;
   - an instance pool per mod;
   - Bevy's ordering, `ModSystems`, and reloading by set;
   - the warning about unordered conflicting systems.
2. Per-frame fuel per mod, and epoch interruption (done).
3. Drop elaboration and a freeing allocator (needed by the standard library too: see [STD.md](STD.md)).
4. `Send`/`Sync` in the type checker (done).
5. Shared memory, atomics and per-thread stacks in code generation; `std::sync::atomic` (done).
6. `std::thread::spawn`, `join` and `scope`; `Arc`, `Mutex`, `RwLock`, `Condvar` and `mpsc`, behind the `threads` capability; deadlock errors. (Done.)
7. Parallel queries in mods (`par_iter`).
8. Threads in the browser (Web Workers, cross-origin isolation).
