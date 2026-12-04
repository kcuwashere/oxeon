# Memory: plan

How Oxeon comes to free memory and run destructors as Rust does: drop elaboration in MIR, `Drop` impls, and an allocator that frees, for programs that run for a long time. Mods keep the per-call arena. This is a plan; the roadmap tracks it in M2 (drop elaboration), M7 (the allocator) and M8 (`Rc`, `RefCell`).

## Where things stand

- **Steps 1 to 3 are done.** Drops are elaborated in MIR as Rust places them, `Drop` impls run, and the prelude's types give their memory back:
  - `__free(ptr, size, align)` and `__realloc(ptr, old, new, align)` (MIR's `Intrinsic::Free` and `Realloc`);
  - `Vec` (and so `String`) frees its buffer when dropped, and a `Box` its block after what it holds; a growing `Vec` uses `__realloc`;
  - a `Vec` the compiler makes to view an array's or slice's elements has `cap` 0 and owns nothing.
- **Memory still comes from a per-call arena.** `__alloc` bumps the `oxeon_heap` global, which the host resets before each call. Under it, `__free` takes back only the last block given out, and `__realloc` grows the last block where it is. So a loop that allocates and drops what it allocated stays in the same memory, and a `Vec` built by pushing doesn't leave its old buffers behind; blocks freed out of order (a `Box<String>`: the `String`'s buffer, then the box) wait for the call's end.
- **`Vec` drops its elements** (when `T` needs it: `__needs_drop::<T>()` is a constant), and `IntoIter`, `drain`, `truncate`, `retain` and the rest drop exactly what they don't hand out. So does `HashMap`, which also frees its key and value slots (and the old ones when it grows).
- **`Rc` and `Arc` free their block** (step 5): the value is dropped with the last `Rc`, and the block, which also holds the counts, is given back with the last `Rc` or `Weak`, as in Rust. `Weak` (`downgrade`, `upgrade`) keeps the block, not the value.
- **Step 4 is done for programs with `fuel = "unlimited"`:** they're compiled with a free-list allocator (`oxeon_compiler::Options::free_list`). Its blocks are powers of two from 16 bytes up to 4 KiB, and above that four sizes to each power of two (5, 6, 7 and 8 eighths of it), so a block is at most a quarter bigger than asked for; one list per size, with no header (`__free` is given the size); a new block comes from the heap, aligned to 16. The module exports it as `oxeon_alloc`, so the text the host puts in its memory (`format!`, a caught panic's message) can be freed like the rest, and the host never resets its heap between calls. Frame loops (`--frames`) still use the arena, with a fresh heap each frame.

## Goals

1. **Rust's drop semantics.** A value is dropped when it goes out of scope, in reverse order of declaration. Fields are dropped after the value's own `drop`, in declaration order. A moved-from value isn't dropped, and `std::mem::drop(x)` drops early. Code that relies on when `drop` runs behaves as in Rust.
2. **Nothing for values that don't need it.** Numbers, `bool`, `char`, references, and structs, enums and tuples made only of those need no drop code. Most mod code compiles exactly as today.
3. **Mods keep the arena.** It's the fastest allocator there is, and a call can't leak past its end. For mods, freeing is a no-op, except that `drop` impls run.
4. **Programs get a freeing allocator** when they run long. Memory is reused, so a loop that allocates and drops doesn't grow.
5. **Deterministic.** No garbage collector and no background work: drop runs exactly where Rust would run it.

## 1. Drop elaboration in MIR

- **What needs dropping.** A type needs drop if:
  - it has an `impl Drop`;
  - it owns memory (`Box<T>`, `Vec<T>`, `String`, `HashMap`, ...; the prelude's types say so through their own `Drop` impls);
  - or any of its fields or variants' fields needs drop.
  This is computed once per type, like layouts.
- **Where drops go.** MIR gains a `Drop(place)` statement, inserted when building MIR:
  - **Scope ends:** at the end of a block, for its variables in reverse order, and on every way out of it (`return`, `break`, `continue`, `?`).
  - **Temporaries:** at the end of the statement that made them, as Rust does. Those in a `let`'s initializer live as long as the variable when it borrows them.
  - **Assignments:** `x = y` drops `x`'s old value first, unless `x` is uninitialized.
  - **Partial moves:** after `let a = s.field;`, only the fields of `s` that weren't moved are dropped.
- **Drop flags.**
  - A variable that's moved on only some paths (`if c { consume(x) }`) gets a flag, set when it's initialized and cleared when it's moved.
  - The drop at the end of the scope checks the flag.
  - The borrow checker already works out, at each point, which places may be moved. Elaboration uses the same dataflow, so a flag is only added where a place is maybe-moved, not everywhere.
- **Panics unwind.** A panic drops what the frames it leaves hold, innermost first, up to the `catch_unwind` that catches it (or out of `main`), as in Rust. Without WebAssembly's exceptions:
  - Drop elaboration gives each function with drop flags a cleanup: a `Drop` of each flagged local, the last declared first, ending in `Resume`. Code generation makes it a function of its own, which reads the function's frame.
  - A function that may panic (it panics, divides, calls one that may, or calls through a pointer) puts an entry `(next, its cleanup's table slot)` in its frame on entry, linked from the global `oxeon_unwind`, and takes it off before it returns. It writes its drop flags to the frame too, for the cleanup. A function that can't panic does neither.
  - A panic calls the unwinder (`oxeon_unwind_run`), which takes each entry off the list and calls its cleanup, then traps as before. `catch_unwind` starts the list afresh around its closure. The host calls the unwinder after catching a trap Rust panics on (dividing by zero), whose frames are still there until it resets the stack.
  - A panic in a cleanup doesn't unwind again and isn't caught (Rust aborts). Running out of fuel or memory and stack overflows don't unwind.
  - Why not WebAssembly's exceptions (`try_table`)? Measured on the reference programs, they made modules 4–9% larger against 9–21%, but Cranelift spills every value live across a call that may throw (it treats such calls as clobbering every register), which made the long-running service 10% slower against 1%, and the runner needed Wasmtime's garbage collector (+282 KB). Registered cleanups cost about 1.2 ns a call of a function that registers one (4% in a loop of nothing else).

## 2. `Drop` impls

- **`impl Drop for T`'s `drop(&mut self)`** runs where elaboration puts `Drop(place)`, then the fields' drops run.
- **Rust's errors:**
  - calling `x.drop()` directly is E0040, with the fix `drop(x)`;
  - a type that's both `Copy` and `Drop` is E0184;
  - a `Drop` impl for a type with fewer generic bounds than the type itself is E0367.
- **`std::mem::drop(x)`** is an ordinary function in the prelude (`fn drop<T>(_x: T) {}`): moving `x` into it ends its scope there. `std::mem::forget(x)` moves it without dropping it.
- **Mods' systems.** A mod's own component and resource types don't run `drop` when the game removes them: the game holds their bytes, not Oxeon values. That's documented. A `Drop` impl on such a type is a warning.

## 3. Memory the prelude's types own

- **`Box`, `Vec`, `String` and `HashMap` implement `Drop`:** dropping one frees its buffer through a new intrinsic, `__free(ptr, size, align)`. `Vec<T>`'s drop also drops its elements when `T` needs drop.
- **`Vec` and `String` free the old buffer when they grow.**
- **Under the arena, `__free` is a no-op,** except when the block being freed is the last one allocated: then the arena's top moves back. That cheaply reclaims the common "grow, then grow again" pattern even in mods.

## 4. A freeing allocator for programs

- **Which allocator.** It's chosen per module when it's compiled. Mods, and programs that make one call (`oxeon run` without `--frames`, an executable without `[run]`), use the arena. Long-running programs, those with `[run]` frame loops or `fuel = "unlimited"` (PROGRAMS.md), use the free-list allocator.
- **What it is.** Written in Oxeon, in the prelude, so it's tested like any other code:
  - size classes (16, 32, 64, ... bytes) with a free list each, for small blocks;
  - a first-fit list with coalescing, for larger ones;
  - growing memory with `memory.grow`, which never shrinks, as in Rust's `wasm32` targets.
- **The sandbox.** The memory limit still applies. Running out ends the call with `OutOfMemory`, as today.
- **Threads** need it to be thread-safe: a lock first, then per-thread caches (THREADS.md step 3).
- **Checking it.**
  - Tests compile programs with an allocation counter (a debug build of the allocator) and assert that a loop which allocates and drops stays flat.
  - A leak check on exit, in tests, reports blocks still allocated.

## 5. What it unlocks

- **`Rc<T>` and `Weak<T>`,** with reference counts and `Drop`; `Cell<T>` and `RefCell<T>` (whose `Ref`/`RefMut` guards release the borrow in `drop`).
- **Long-running programs:** PROGRAMS.md's `[run]` frame loops and `fuel = "unlimited"`.
- **Threads' `Arc`, `Mutex` and `MutexGuard`** (THREADS.md).
- **Files and other OS handles** that close on drop (STD.md, WASI).

## Costs

- **Code size and speed.** Drop calls are only inserted for types that need drop, so arithmetic-heavy code, the common case for mods, doesn't change. Code that uses `Vec` and `String` gains a call where each goes out of scope. Under the arena, that call is cheap.
- **Compile time.** Elaboration is one more pass over MIR, with the borrow checker's move dataflow reused. It only runs on functions that are compiled.

## Order

1. **Elaboration, with nothing to drop yet:** `needs_drop`, the `Drop(place)` statement, scope ends, temporaries, assignments and drop flags. Tested by checking where drops land in MIR (`oxeon_mir::pretty`), against what rustc does for the same code.
2. **`Drop` impls run:** user `drop`, field drops, `std::mem::drop` and `forget`; E0040, E0184, E0367.
3. **`__free` and the prelude's types' `Drop`:** freeing under the arena (no-op, or moving its top back), and `Vec`/`String` freeing old buffers when they grow.
4. **The free-list allocator** for long-running programs, chosen per module; allocation-count and leak tests.
5. **`Rc`, `Weak`, `Cell`, `RefCell`** (STD.md step 10), then PROGRAMS.md's long-running programs, then threads.

## Open questions

- Whether mods should ever use the free-list allocator, for a mod that builds large temporary structures in one call. The arena with "free the last block" may be enough; measure first.
