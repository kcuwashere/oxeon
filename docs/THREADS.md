# Threads: plan

How Oxeon code comes to run on more than one thread: mods, by running their systems in parallel inside Bevy's scheduler, and standalone programs, through `std::thread` as in Rust. This is a plan; nothing here is built yet. The roadmap tracks it as M7.

## Where things stand

- Mods' systems run one after another, from one exclusive Bevy system (`run_mods` in `crates/oxeon/src/lib.rs`) that holds `&mut World`. A mod can't slow the game's own parallel systems, but mods never run in parallel with each other or with the game.
- Each mod is one Wasmtime instance (one store, one linear memory). A system call gets fresh fuel and a fresh heap: the host resets `oxeon_heap`, and nothing a call allocates outlives it. Mod state lives in components and resources, not in the instance.
- Standalone programs (`oxeon run`, executables from `oxeon build`) are one instance on one thread. With `--frames`, they run one call per frame.
- Code generation targets single-threaded WebAssembly: an unshared memory, a shadow-stack pointer and a bump heap in globals.

That last-but-one point matters most: **an instance keeps nothing between calls**. Any instance of a mod's module can run any of its system calls, so a mod's parallelism doesn't need shared memory at all.

## Mods: parallel systems

Mods stay single-threaded inside a call. What runs in parallel is calls: different systems, of one mod or of several, at the same time, scheduled by Bevy like the game's own systems.

### Step 1: mod systems as real Bevy systems

This is already on the roadmap (M4). Each mod system becomes a Bevy system, built at runtime, in the schedule its `add_systems` call names:

- Its parameters (`Query<(&mut Health, &Regen)>`, `Res<Time>`, `ResMut<Score>`, `MessageReader<Hit>`) become Bevy's dynamic system parameters (`QueryBuilder` with component ids, resource access by id). Its access is then known to the scheduler, which runs it in parallel with every system it doesn't conflict with.
- Commands and messages it writes are recorded host calls already. They go through Bevy's deferred `Commands` and message buffers, applied at the schedule's sync points, as for Rust systems.
- Change ticks come from Bevy's system state, instead of the per-mod table.
- Ordering (`.before`, `.after`, `.chain()`, sets, `run_if`) comes from the mod's `add_systems` call, with Bevy's meanings.

### Step 2: one engine, a pool of instances per mod

A Wasmtime `Store` is `Send` but not `Sync`: one store runs one call at a time. So that two systems of the same mod can run together:

- Each mod has a compiled `Module` and an `InstancePre` (imports resolved once), shared by all threads.
- Instances come from a pool per mod, created on demand up to a limit (by default the number of Bevy's compute threads), using Wasmtime's pooling allocator so creating one is cheap.
- A system call takes any free instance, refuels it, resets its heap, runs, and gives it back. No call depends on which instance it gets, since instances hold no state between calls.
- A mod that fails is disabled as a whole: its pool is dropped.
- Memory limits apply per instance. A mod's total is the limit times its pool size, which `OxeonPlugin` can cap.

### Step 3: per-frame budgets and fairness

- **Fuel per frame per mod:** each call still gets its own budget. On top of that, a mod's calls in a frame draw from a frame budget (an atomic counter), so a mod with many systems can't use more of a frame than one with few. This answers DESIGN.md's open question on where the per-frame budget is enforced.
- **Wall-clock limit:** Wasmtime's epoch interruption stops a call that takes too long however it spends its fuel. A host thread advances the epoch.

### Step 4 (later): parallel queries

`query.par_iter_mut().for_each(|(mut hp, regen)| ..)` as in Bevy:

- The host splits the query's rows into batches and runs the closure's body on several pooled instances at once.
- Code generation exports the closure as a function taking a batch.
- The borrow checker already ensures the closure can't reach the other rows.

### What stays the same

- **Determinism:** the deterministic profile (planned) runs mod systems one at a time, in a fixed order, through Bevy's single-threaded executor.
- **The browser:** Bevy on `wasm32-unknown-unknown` runs its systems on one thread, so mods run one at a time there, with the same code. Nothing in steps 1 to 4 needs threads in the browser.

## Standalone programs: `std::thread`

Programs get Rust's threads: `std::thread::spawn`, `JoinHandle`, `std::thread::scope`, and `std::sync` (`Arc`, `Mutex`, `RwLock`, `Condvar`, atomics, `mpsc` channels). Since the API is Rust's, a program that uses it stays valid Rust.

### The model: shared memory, one instance per thread

This is WebAssembly's threads proposal, supported by Wasmtime and by browsers:

- The program's linear memory is **shared** (`(memory 1 1024 shared)`).
- Each thread is its own instance of the module, importing that one memory. Globals aren't shared, so each thread has its own shadow-stack pointer and fuel counter for free.
- `thread::spawn` is a host call. The host creates an instance on a new OS thread and calls an exported trampoline with the closure's address. The closure is boxed into the shared heap, as `Box<dyn FnOnce() + Send>` would be.
- `join` waits for the thread's result. A panic on a thread becomes `Err` from `join`, as in Rust, instead of ending the program.

### What the compiler needs

1. **Shared memory and atomics in code generation:**
   - declare the memory shared, with a maximum (required for shared memories);
   - emit `memory.atomic.*`, `i32.atomic.rmw.*` and `atomic.fence` for `std::sync::atomic`;
   - give each thread its own stack region, set by the trampoline.
2. **An allocator that frees.** The per-call arena works for systems and for one call of `main`. Threads that run for a long time, and data shared between them, need memory that's freed when it's dropped:
   - first, drop elaboration (M2) and a free-list allocator, behind a lock or per-thread caches;
   - mods keep the arena.
3. **`Send` and `Sync`:**
   - auto traits, computed from a type's fields, with Rust's rules (`Rc` and `&Cell` aren't `Send`, raw pointers are neither);
   - checked where `spawn` and `scope` require them.
4. **The `std::sync` types,** written in Oxeon on atomics:
   - `Mutex` and `Condvar` on `memory.atomic.wait32` / `notify`;
   - `Arc` on atomic reference counts;
   - channels on a `Mutex`-protected queue.

### Sandbox

- **A `threads` capability**, off by default, with a limit: `[sandbox] threads = 8`. `oxeon run --allow threads` turns it on.
- **Fuel:** each thread has its own budget for each call it makes, and a program-wide budget across threads ends the run.
- **Memory:** the memory limit is shared by all threads, since the memory is.
- **Exit:** when `main` returns, the host stops the remaining threads, as Rust's process exit does.

### The browser

Threads need Web Workers sharing a `SharedArrayBuffer`. That needs the page to be cross-origin isolated (`Cross-Origin-Opener-Policy` and `Cross-Origin-Embedder-Policy` headers). The playground and book runners would set them. Until then, a program that spawns threads is refused in the browser with a clear error.

## Order

1. Mod systems as Bevy systems (M4's open item). This gives mods parallelism through Bevy, with no change to the language or runtime.
2. The instance pool, so two systems of one mod can run at once.
3. Per-frame fuel per mod, and epoch interruption.
4. Drop elaboration and a freeing allocator (needed by the standard library too: see [STD.md](STD.md)).
5. `Send`/`Sync` in the type checker.
6. Shared memory, atomics and per-thread stacks in code generation; `std::sync::atomic`.
7. `std::thread::spawn`, `join`, `scope`; `Arc`, `Mutex`, `RwLock`, `Condvar`, `mpsc`, behind the `threads` capability.
8. Parallel queries in mods (`par_iter`).
9. Threads in the browser (Web Workers, cross-origin isolation).
