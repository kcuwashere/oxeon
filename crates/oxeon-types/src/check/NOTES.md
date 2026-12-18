# The type checker (`check/`): a map

Facts only; add a line when a PR learns something a later agent would need.

## Files (`check.rs` declares them)
- `body.rs`: walk over items, a function's context, what's left once a body is typed. `items.rs`: signature tables (structs, enums, fns, impls); `method(owner, name)`, `method_names`.
- `expr.rs`: expressions, incl. `ExprKind::MethodCall` (~l.509) and `builtin_op`. `call.rs`: calls, paths to fns, `loop_item_by_method`. `pat.rs`, `structs.rs` (fields, literals, map indexing), `ops.rs` (operators; `method_for_receiver`, which skips associated fns without `self` via `Tables::method_with_self`), `array.rs`, `ord.rs` (`max`/`min`/`clamp`), `convert.rs` (`From`/`Into`/`TryFrom`, `?`), `coerce.rs`, `closure.rs` (a closure's type), `captures.rs` (what it captures), `fmt.rs` (format macros), `exhaustive.rs` (E0004/E0005), `lifetimes.rs` (which params a result borrows, with the lifetimes bounds give the result's type parameters and associated types (`bound_lifetimes`: `'a` for `-> T` with `T: From<&'a str>`, `-> T::Out` with `T: Mk<'a>`; `Self::Out` takes any named parameter lifetime), what may be stored through a reference parameter (`stores_into`, `store_via`: a `self` stands for the impl's or trait's type parameters too), and `record_borrow_params`: the type parameters a bound can make from a borrow, `T` in `T: From<&'a mut i32>` or `F: FnOnce(&'a mut i32) -> T`, for the borrow checker), `infer.rs` (variables, unify).
- `lazy.rs`: library bodies are checked only when used (`check_used_prelude`, `collect_pending`); a library fn nothing calls is never checked, so a bug there shows up only when a program uses it.
- `traits.rs`: all bound/impl logic (below). `tests.rs`: unit tests; most language tests are `crates/oxeon-compiler/tests/*.rs`.

## Traits and impls (`traits.rs`)
- `record_self_bounds` / `record_fn_bounds`: bounds from generics; `normalize_bounds`, `projection_of` (`T::Item`).
- `implements(ty, tr)` (~l.627): impl for the type, a bound, Debug/Display by what prints, or a blanket impl whose bounds are met (`meets_bounds`). `check_trait_bounds` checks calls; `check_later_bounds` those deferred.
- `infer_from_impls` / `infer_impl` (~l.803): with something unsolved (`Ty::Infer`) in `Self` or the bound's args, picks the one impl that fits and unifies. `could_be` tries an impl's type and undoes the unification; it ignores the bound's args until PR #416 (open) adds them. Trap: impls for `T` and `&T` (`Product<u64>`, `Product<&u64>`) both match a `u64`; matching only `Self` leaves two, nothing is decided and literals default to `i32`. The bound's arguments must be compared too.
- Methods not found on the type: `blanket_method`, `shaped_method` (slices/arrays), `method_through_deref`, `clone_through_deref`, `blanket_assoc_fn` (paths).
- Auto traits `check_auto_traits`/`auto_walk`; `is_copy`, `cloneable`, `comparable`, `hashable`.

## Captures (`captures.rs`)
- A closure's parameters' lifetimes (`closure.rs`): `ClosureInfo::own_lifetimes` marks a parameter whose type has a `&` inside its reference in a closure with no expected signature, which is only a `let f = |..| ..;` with no type written (`FnCx::closure_unexpected`); `untyped`, a parameter with no type. Borrowck's `env_stores.rs` turns stores into such a parameter into `STATIC` pairs, checked by `check_own_lifetimes` (E0597); `own_ref`, a parameter that is itself a reference written without a lifetime, whose argument's borrow `env_stores.rs` then never stores into another parameter (only what's behind it).
- `analyze_captures` runs at the end of `finish`, over a function's closures from the innermost out, once all types are in `TypeckResults`: until then `ClosureInfo::captures` is empty. So is `ClosureInfo::changes` (calling it needs a `mut` variable; borrowck reads it). What depends on captures waits for it: `closure_pointers` (a closure as `fn`), `later_auto_traits` (`Send`), `repeated_closures` (where a closure must be `Fn`/`FnMut`: a bounded parameter in `call.rs`, `-> impl Fn*` in `body.rs`, a `dyn Fn*` in `dyn_coercion`; E0507 for a closure written there, E0525 for one given by a variable, as rustc).
- `PlaceUses` is rustc's `ExprUseVisitor` (each place used and how), `min_captures` its `upvar.rs`. A new expression or pattern needs an arm there that says what it reads, borrows or moves.
- The lowering (`oxeon-mir/src/build/captures.rs`) refuses a body that uses more of a variable than was captured ("using more of a variable than it's known to capture"): the walk missed a use, or the lowering reads more than the program does.

## Adding a std item
- Library source in `crates/oxeon-types/library/{core,alloc,std,bevy}`; most items need no checker change. `*.gen.ox` come from `src/prelude/generate.rs`: edit that, then `scripts/gen-library.sh` (`generated_library_is_current` fails otherwise).
- Lang items: `#[lang = ".."]` collected in `resolve.rs` (`LangItem`, `collect_lang_items`, ~l.140/772). WASI imports: `__wasi_*` in `core/types.ox`, resolved in `resolve.rs` (~l.987). A new host function starts in `oxeon-host`.
- A std item that works: flip its row in `crates/oxeon-compiler/tests/std_survey.tsv` (`missing` to `ok`) and check the roadmap.
- Default type parameters: `Tables::adt_defaults` (structs/enums, filled in `lower` by `with_defaults` when fewer arguments are written; E0107 for wrong counts is `generic_count_problems`) and `type_aliases` (aliases). A library interior-mutable type must hold `Cell`, `UnsafeCell` or an atomic so `changes_through_shared` (`items.rs`) finds it for mods' `static_in_mod`.
- Needs a checker rule the library can't say (const-generic lengths): see `array.rs`, `ord.rs` (the checker picks the callee via `call_overrides`).
- A slice method the library defines on `Vec` must also be listed in `expr.rs`'s `allowed` (and `changes` if it changes elements) for arrays and slices to reach it (`chunks_mut`).

## Closures' `Copy`/`Clone`
- `Copy` and `Clone` aren't library traits: bounds are recorded by name (`copy_params`; `copy_clone_bounds` says which calls need them, as `method_where` does for traits). A closure's `F: Copy`/`F: Clone` and `c.clone()` wait in `later_closure_traits` until captures are known (`report_closure_trait`); the MIR clones a closure capture by capture (`clone_place`, `closure_captures` in `oxeon-mir/src/build/derive.rs`).
- `is_copy`/`cloneable` answer for a closure only once `FnCx::captures_known` (set in `analyze_captures`); before, a closure is neither. So `finish` runs `copy_checks` (`[v; n]`), `vec_clone_checks` and `clone_checks` after `analyze_captures`, and a type holding a closure that fails is reported by `report_closure_trait` (E0277 naming the capture, as rustc).
- A `fn` pointer or a `Box<dyn Fn>`/`&dyn Fn` as a `dyn Fn*`: its method table's slot is the library's `__dyn_call_{mut,once}_N` (`core/types.ox`, up to 3 arguments), picked in `oxeon-codegen`'s `vtable`.

## Casts (`expr.rs`, `cast`/`cast_check`)
- `e as T` is rustc's `check_cast`: a coercion (tried with `coerce`; what it reports becomes E0605) or a primitive cast by `CastTy`. A side still a general variable, or literals in a non-pointer target (`(1, 2) as (u8, u8)`), waits for the end of the body (`later_casts`). The library's own casts are only checked as coercions (`Tables::library`, `library_span`, `own_len`): it writes `u32 as char`. MIR lowers a cast to a reference or to the same type as its operand.

## Calls through `Deref`
- A callee that isn't callable but whose `Deref` target is a closure, a `fn` pointer or a `dyn Fn*` (`(u.f)()` on an `Rc<dyn Fn()>`) is recorded in `TypeckResults::callee_derefs` by the callee's span (`callee_through_deref` in `expr.rs`); the MIR calls the target through `deref_through`. A `dyn FnMut`/`dyn FnOnce` there is E0596/E0507 (`dyn_call_through_deref`); a changing closure is refused by borrowck (E0596).

## Traps
- A silent wrong result (not an error) usually means inference defaulted a literal to `i32`: check `infer_impl`.
- Test expected output comes from `rustc`, not from what Oxeon prints.

## Names (`resolve/`, before checking)
- A mod's game (`bevy_prelude` and the bindings: the root's items after the library) is collected and walked in a module of its own, `Resolver::game` (its code means its own types), with `host` (`bevy::`) holding the same plus `#[oxeon_host_only]` items. The root looks there last (`lookup_in_module`, after its items, imports and globs; `lookup_prelude` for other modules of a package), so a mod's own `Health` shadows the game's, as an item shadows a glob in Rust. An import or glob that leads only outside the file (`use bevy_ui::Node;`, `Res::External`) still yields to the game's name: example mods import Bevy's crates for rustc. E0428 (two items) is `declare_in_module`'s, E0255 (an import beside an item, any namespace both have; a `macro_rules!` only if `#[macro_export]`ed in the root, as other macros are textual) `check_import_clashes`. A bare name in a submodule without imports is neither the root's nor the game's (left out with a note; rustc's E0412). Not yet: E0659 (two globs bringing one name: the first glob wins). Tests: `resolve/tests.rs`, `oxeon-compiler/tests/own_names.rs`.

## Privacy
- Field privacy is the resolver's: `record_field_scopes` (`resolve/collect.rs`) stores where each private field is visible; struct literals, `..base` and patterns get E0451 in `resolve/walk.rs`; `a.b` records its module there and `structs.rs` `field()` gives E0616 through `Resolution::field_visible_at`. The whole library is one scope, the game's items (the root's after the library) are `host`'s. A tuple struct's constructor (`check_ctor_privacy` in `walk.rs`, calls and tuple-struct patterns) is private when any field is: E0603 through a module path, E0423/E0532 through a `use`. Other item privacy (E0603) isn't checked yet.
