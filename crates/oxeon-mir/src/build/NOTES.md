# MIR lowering (`build/`): a map

Facts only; a PR that changes this area keeps this file current. Line numbers are approximate.

## Files (`build.rs` declares them)
- `build.rs`: `Builder`, entry points `build_fn` (~l.294) and `build_closure` (~l.237), `return_type`.
- `expr.rs`: blocks, statements, `let`, expressions, `coerced` (~l.243, unsizing and other coercions), constants. The biggest file; start here for a construct nothing else owns.
- `place.rs`: fields, indexing, slices, derefs, `Index` trait places. `pat.rs`: patterns in two passes (`test`, then bindings). `control.rs`: `?`, `&&`/`||`, `if`, loops, `match`. `for_loop.rs`: `for` over arrays, `Vec`s, ranges, iterators.
- `call.rs`: calls and methods. `intrinsics.rs`: `#[intrinsic]` functions become MIR here (see below). `fmt.rs`: `format!`, logging, `panic!`.
- `derive.rs`: field-by-field compare, clone, hash. `array.rs`: `map`, `each_ref`, `from_fn`. `boxed.rs`: `Box::new` built in the heap. `wide.rs`: `u128`/`i128` as library calls. `overflow.rs`: debug overflow checks. `ecs.rs`: Bevy commands, host calls (`host_call`), queries (`for` loops, `query_get` for `q.get(e)`: a search of the rows by their `Entity` column; both borrow the query with `borrow_query`, a `QueryBorrow` statement only borrowck sees, removed by the `query borrows` lowering in `passes.rs`). `scope.rs`: drop scopes.
- Outside this directory: `borrowck.rs` (loans of locals; `borrowck/behind.rs` the loans of places behind a `&mut`, followed forward through the body with what holds each at a level per reference around it; `borrowck/types.rs` what a type can hold), `drops.rs`, `moves.rs` (the `moves through temporaries` lowering in `passes.rs`, after borrowck and before drop elaboration: `_a = rv; dest = copy _a` becomes `dest = rv`, and a call's result goes straight into the next block's `dest`, when `_a` is a temporary read once and `dest` a `Temp` or `Binding` statement's; a `User` assignment keeps its temporary, so drop elaboration drops the old value after the new one is made; `used_locals` tells codegen which locals need frame room); the MIR types (`Op`, `Intrinsic`, `Rvalue`, `Terminator`) are in `crates/oxeon-mir/src/lib.rs`.

- `captures.rs`: a captured variable is lowered as a field `upvar <def>` of the closure value, as if all of it were there; `resolve_captures` then puts the capture that holds each such place in its stead.
- `drops.rs`: a local moved out of in part has a flag per part (`split_parts`: fields, nested ones, `*b` of a box, and the box's block).
- A call of a `Box<dyn FnOnce>` moves the box into a temporary `b` and calls with `*b` moved out: `drops.rs` then frees `b`'s block alone (`DYN_FREE`, a slot only a `dyn FnOnce`'s method table has), and the body in the table is `Callee::ClosureOnce`, which owns its captures (`Body::owns_env`). A `Box<dyn Fn>`, a `Box<dyn FnMut>` and a direct call of a closure that doesn't consume itself only use it.

## Recipes
- Add an intrinsic: declare it in `library/*/*.ox` as `#[intrinsic] pub fn __x(..);`; add a variant and a `("x", ..)` row to `IntrinsicFn` / `IntrinsicFn::ALL` (`oxeon-types/src/resolve.rs` ~l.309/382); lower it in `intrinsics.rs` (`I::X => Intrinsic::X` or inline MIR); add `Intrinsic::X` in `oxeon-mir/src/lib.rs` (~l.760); emit it in `oxeon-codegen/src/emit/calls.rs` (~l.158). The checker leaves intrinsics bodyless (`check/lazy.rs`), so nothing else changes.
- Add a construct: the checker types it first (`oxeon-types/src/check/`); then give `expr.rs` (or a new file declared in `build.rs`) an arm; scopes and drops follow from `scope.rs`.
- Add a host call (Bevy): `HostFn` variant, `host_call` in `ecs.rs`, the table in `oxeon-host` first.

## Traps
- A new place or temp that holds a value needing drop must be registered with the scope, or `drops.rs` leaks or double-drops it.
- `moves.rs` relies on `StatementKind`: a statement that writes a place already holding a value (one the user reassigns) must be `User`, not `Temp` or `Binding`, or the value would be written straight into it before its old value is dropped. A `Temp` destination whose address is taken anywhere in the body (`&dest`, `&dest.f`) isn't collapsed into either (`borrowed_locals`), so a value is never built in a place a reference to its inputs points to; a `Binding` needn't be checked (nothing can borrow a `let` before it starts), and checking it cost 2% fuel.
- Unit tests for MIR output live in `oxeon-mir`; language behaviour tests are `crates/oxeon-compiler/tests/*.rs`. Inspect with `oxeon mir <file>`.
- A value read through a reference (`*r`, an element) and used after a later borrow must be copied first (`read_now` in `place.rs`): compound assignment's right side and indexes are, so `a[1] += a[0]` and `a[a[0]] += 1` pass borrowck as in Rust. An array's index is read before the array is borrowed; a `Vec`'s after (`index_mut` borrows first: `v[v[0]] += 1` is E0502, as in Rust). A plain assignment whose left side indexes (`v[1] = v[0]`) reads its right side first too.
