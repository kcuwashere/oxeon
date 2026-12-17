# Queries and resources

> Queries with filters, the game's resources and a mod's own resources, Time, the game's methods on its resources, and messages between the game and mods.

## Queries

`Query<D, F>` iterates the entities that have the components in `D` and pass the filter `F`. `D` is a component reference or a tuple of them, optionally with `Entity`; `&mut` items can be changed.

```oxeon
fn report(q: Query<(Entity, &Health), With<Regen>>) {
    for (e, hp) in &q {
        if hp.current <= 0.0 {
            warn!("{e:?} is down");
        }
    }
}

fn changed(q: Query<&Health, Changed<Health>>) {
    for hp in &q {
        debug!("health is now {}", hp.current);
    }
}
```

Filters: `With<T>`, `Without<T>`, `Changed<T>` and `Added<T>`, alone or in a tuple (`(With<A>, Without<B>)`), written out or through type aliases (`type Plain = (Without<Boss>, Without<Shield>);`, generic ones too); the items can be an alias as well. A system with any other filter (`Or<..>`, a type of its own named `With`, a filter written as the query's data) isn't compiled yet, and `oxeon check` says so: it never runs with the filter left out. `Changed` and `Added` are tracked per mod system, as Bevy tracks them per system. Iterate with `for x in &q` or `for x in &mut q` (also `q.iter()` and `q.iter_mut()`).

`q.get(entity)` finds one entity's row, as in Bevy: `Ok` of its items (read-only), or `Err(QueryEntityError)` when the query doesn't match the entity; `q.get_mut(entity)` gives its `&mut` items to change. The error reads as Bevy's ("The query does not match entity 5v0"), and `?` returns it from a system that returns `Result`. Bevy's error also tells an entity that isn't spawned from one the query doesn't match; a mod's says "doesn't match" for both, without Bevy's archetype.

`get` and `get_mut` borrow the query as Bevy's `&self` and `&mut self` do, and the borrow checker holds a mod to it as rustc would: `get_mut` needs `mut q` (E0596), two of its results can't be used at once, nor one inside `for x in &mut q` (E0499), and `get` can't be called while a `get_mut` result is still used (E0502). `for x in &mut q` borrows `q` mutably for the loop, so it needs `mut q` too.

`get` searches the rows the query matched one by one, where Bevy looks the entity up: its time grows with the query's rows. Calling it for each of many entities, against a query of many rows, costs their product; a query that has all the items at once, iterated, doesn't.

```oxeon
// Each child heals the unit it's under.
fn heal_parents(children: Query<&ChildOf>, mut units: Query<&mut Health>) {
    for child_of in &children {
        if let Ok(mut hp) = units.get_mut(child_of.parent()) {
            hp.current += 1.0;
        }
    }
}
```

A system can lend its query to a function, as in Bevy: `helper(&q)` for a `q: &Query<..>` parameter, `helper(&mut q)` for `&mut Query<..>`. The function iterates it (`for x in q.iter()`, `for x in q`), calls `get` and `get_mut` on it, passes it on, and can return references into its rows; `get_mut` needs the `&mut Query`, as in rustc (E0596). The parameter's type is the system query's, filters included: a `Query<&Text, Without<Label>>` is lent as `&Query<&Text, Without<Label>>`, and lending it as `&Query<&Text>` is rustc's E0308. A reference into its rows stays in the system: keeping one in a resource is rustc's E0597. A query lent to a function carries its entities, as one `get` is called on does, so its rows are a little larger. A closure can capture the query too (`let name = |e| q.get(e).ok()`, `let mut shout = |e| { q.get_mut(e) .. }`), borrowing it as rustc does: a closure calling `get` holds a shared borrow while it lives (a `get_mut` meanwhile is E0502), one calling `get_mut` an exclusive one (E0499). A function pointer (`let h: fn(&Query<&Score>) -> u32 = sum; h(&q)`) and a `dyn Fn` (`&dyn Fn(&Query<..>) -> ..`, `Box<dyn Fn(..)>`) take a lent query as a function does. The system can move its query into a closure too (`let summed = move || sum(&q)`, `let mut shout = move |e| { q.get_mut(e) .. }`): the closure reads, writes, lends and moves it on as the system would, and using a query that writes (`&mut` items) after the move is rustc's E0382. A read-only query is `Copy`, as in Bevy: it stays usable after the move, two closures can each take it, and a closure holding only read-only queries is `Copy` and `Clone`. A closure the host keeps (one observing an entity) can't hold it, as rustc refuses too (the query lives only for the system's call): it's refused with a note. A function can return a lent query (`fn pick<'a>(a: &'a Query<..>, b: &'a Query<..>, first: bool) -> &'a Query<..>`, `-> &'a mut Query<..>`, `-> Option<&'a Query<..>>`, unwrapped with `.unwrap()` or matched), or a closure capturing one (`-> impl Fn() -> u32 + 'a`), and a lent query's variable can be assigned again (`let mut cur = &a; ... cur = &b;`, `let cur = if first { a } else { b };`). Lifetimes keep each inside the system's call, as in rustc: an observer can't capture one (E0597).

```oxeon
// The same, with the healing in a function the system lends its query.
fn heal(units: &mut Query<&mut Health>, unit: Entity) {
    if let Ok(mut hp) = units.get_mut(unit) {
        hp.current += 1.0;
    }
}

fn heal_parents(children: Query<&ChildOf>, mut units: Query<&mut Health>) {
    for child_of in &children {
        heal(&mut units, child_of.parent());
    }
}
```

### Components that own memory

A mod's own component may hold `String`s and `Vec`s too (`Option<String>`, a `Vec` of `String`s, structs and enums holding them), as in Bevy: each entity's value is its own, and a system that pushes to a `&mut` item's `Vec` finds the new elements there the next frame.

```oxeon
#[derive(Component)]
struct Name(String);

#[derive(Component)]
struct Trail { steps: Vec<u32> }

fn walk(mut q: Query<(&Name, &mut Trail)>) {
    for (name, mut trail) in &mut q {
        let n = trail.steps.len() as u32;
        trail.steps.push(n);
        println!("{} {:?}", name.0, trail.steps);
    }
}
```

- **Where it lives:** the host keeps each entity's value between calls, as it keeps a resource that owns memory: a query copies it into the call's memory, and a `&mut` item's copy is taken back after the call when it changed. `commands.spawn` and `insert` copy the value when the call ends. The copying costs time in proportion to what the rows a system takes own.
- **How much:** what a mod's components own counts toward its 16 MiB with its resources (below); despawning an entity, removing or replacing the component frees its part. A call that would spawn, insert or grow past it fails and changes nothing; the mod's other systems run on (with a `ModFailurePolicy` that keeps them running).
- **Hot reload:** keeps the values when the component's type is the same, as for other components. One whose layout changed, owning memory before or after, isn't moved to the new layout yet: its values are removed, with a warning.
- Saving (`oxeon::save`) and the inspector (reflection: `ModType::reflect`, `apply`) see such a component as its real type: a `String` field as a `String`, a `Vec` as a list. An edit, or a save loaded, counts toward the mod's 16 MiB as the mod's own writes do: past it, it's refused and the component stays as it was; the mod's next system sees what was written.
- **Not yet:** such a component's type can't have `impl Drop` (refused, as Bevy would run it when the component goes). A component a dependency shares between mods holds plain data only.

## Resources

`Res<T>` reads a resource, `ResMut<T>` changes it. The game's resources need `expose_to_mods` and `#[reflect(Resource)]`. A mod declares its own with `#[derive(Resource)]` and adds them in `plugin`:

```oxeon
#[derive(Resource, Default)]
struct Combo {
    count: u32,
}

#[derive(Resource)]
struct Settings {
    bonus: u32,
}

fn score(mut combo: ResMut<Combo>, settings: Res<Settings>, mut score: ResMut<Score>) {
    combo.count += 1;
    score.points += combo.count * settings.bonus;
}

pub fn plugin(app: &mut App) {
    app.init_resource::<Combo>()                  // all zeros; needs Default
        .insert_resource(Settings { bonus: 2 })   // a starting value
        .add_systems(Update, score);
}
```

A hot reload keeps a resource that `init_resource` added and replaces one that `insert_resource` added, as Bevy's would. Only the mod that declares a resource sees it.

### Resources that own memory

A mod's own resource may hold `String`s and `Vec`s (in its fields, or in structs, enums and `Option`s it holds), and keeps them from frame to frame as in Bevy: a system that pushes to a `Vec` in a `ResMut` finds the new elements there the next frame.

```oxeon
#[derive(Resource, Default)]
struct Journal {
    lines: Vec<String>,
}

fn note(mut journal: ResMut<Journal>) {
    let n = journal.lines.len();
    journal.lines.push(format!("frame {n}"));
}

pub fn plugin(app: &mut App) {
    app.init_resource::<Journal>().add_systems(Update, note);
}
```

- **Where it lives:** the host keeps the value between calls. Each call that takes it (`Res` or `ResMut`) gets a copy placed in the mod's memory, and a `ResMut` system's copy is taken back after the call when it changed. That copying costs time in proportion to what the resource owns: a few hundred kilobytes each frame is fine; a resource of megabytes taken by a system every frame is slow, so keep large data in a few resources that only the systems needing them take.
- **How much:** a mod's resources (with its components, messages and events still held, `Local`s and closure systems' captures) own at most 16 MiB together, counting what their `String`s and `Vec`s hold (or the mod's memory limit, if that's smaller). A call that would grow them past it fails and changes nothing: the resource stays as the last call left it, as it does when a call fails for any other reason.
- Saving (`oxeon::save`) and the inspector (reflection: `ModType::reflect`, `apply`) see such a resource as its real type: a `String` field as a `String`, a `Vec` as a list. An edit, or a save loaded, counts toward the mod's 16 MiB as the mod's own writes do: past it, it's refused and the resource stays as it was; the mod's next system sees what was written.
- **Not yet:** such a resource's type can't have `impl Drop` (refused, as Bevy's would run it when the resource goes). A resource a dependency shares between mods holds plain data only (numbers, `bool`, `char`, and structs, enums and `Option`s of those). A mod's own messages and events can't hold a `String` or a `Vec` yet (its components can, below).

### State between calls

Each call of a mod's system starts from fresh memory, so state kept anywhere but a resource or a `Local` would reset after every call. A mod refuses it where it could go unnoticed: a `static mut`, a `static` that changes through `&` (one holding an atomic, a `Mutex`, a `RwLock`, a `Cell`, `RefCell`, `OnceCell`, `LazyCell` or `UnsafeCell`, a `OnceLock` or `LazyLock`) and `thread_local!` are errors (`static_in_mod`). Keep the state in a resource of the mod's (`ResMut<T>`), or a system's own in a `Local<T>`. Immutable `static`s and `const`s work as in Rust.

### A system's own state: `Local<T>`

A `Local<T>` parameter is a value only that system sees, as in Bevy: it starts from `T::default()` on the system's first run and keeps what the system leaves in it from one run to the next. Each system has its own: two systems taking `Local<u32>` count apart, and so do the same function added twice, or to two schedules. Observers take them too (one for each `add_observer` of a function, one for each entity's closure observer).

```oxeon
fn report(mut frames: Local<u32>, mut seen: Local<Vec<String>>) {
    *frames += 1;
    seen.push(format!("frame {}", *frames));
    println!("{} frames, last {:?}", seen.len(), seen.last());
}

pub fn plugin(app: &mut App) {
    app.add_systems(Update, report);
}
```

- **What it holds:** numbers, `bool`, `char`, `Entity`, `String`, `Vec`, `Box`, `Option`, the collections (`HashMap`, `HashSet`, `VecDeque`, `BTreeMap`, `BTreeSet`, `BinaryHeap`), `Cell`, `RefCell`, `Arc` and `std::sync::Weak` (see the closure observers below) and the mod's own structs and enums of them, kept by the host as a resource owning memory is: each call gets a copy, taken back after the call. `T` needs `Default` (`error[E0277]` otherwise; Bevy asks for `FromWorld`, which `Default` gives) and `Send`, as in Bevy: a `Local` holding an `Rc` is rustc's `error[E0277]` (`Rc<..>` cannot be sent between threads safely).
- **How much:** what `Local`s own counts toward the mod's 16 MiB with its resources. A call that fails (a panic, running out of fuel, growing past the 16 MiB) leaves its `Local`s as the last call left them.
- **Hot reload:** each `Local` starts again from `T::default()` when the mod reloads (its type may have changed); unloading the mod drops them. Bevy has no reload to compare with.
- **`impl Drop`:** a `T` with an `impl Drop` is dropped in the mod when its system goes, as Bevy drops a system's state: when the mod unloads, and when it reloads (the old version's values are dropped before the new version's `plugin` runs). One system's `Local`s drop in the order they're written, as in Bevy. A `Drop` runs under the mod's fuel and time limits; one that panics or runs out of fuel is reported like a failed call, and the value is freed all the same. These drops share the frame's fuel (`fuel_per_frame`) with the old version's systems, so a frame that used most of it can leave some undropped: they're freed without their `Drop` running, and the mod's log gets one warning saying how many. When the game exits with the mod loaded, the `Drop` doesn't run (Bevy would run it as the app drops its systems). A `Local` whose system never ran was never made, so it has nothing to drop.

### Closures as systems

A closure passed to `add_systems` runs as a system, as in Bevy: with or without system parameters (`move || ..`, `move |mut q: Query<&mut Hp>| ..`, `move |mut commands: Commands| ..`, each parameter written with its type), alone, in a tuple, in a `chain` or ordered `before`/`after` a function. What it captures is its own, kept like a `Local<T>`: it starts as `plugin` left it and keeps what each run changes, so a captured counter counts 1, 2, 3 over three frames.

```oxeon
pub fn plugin(app: &mut App) {
    let mut frames = 0u32;
    let mut seen = String::new();
    app.add_systems(Update, move || {
        frames += 1;
        seen.push('.');
        println!("{frames} {seen}");
    });
}
```

- **What it captures:** what a closure observer can: numbers, `bool`, `char`, `Entity`, `String`, `Vec`, `Box`, `Option`, the collections (`HashMap`, `VecDeque`, `BTreeMap`, ..), `Arc`s (shared with their clones, as below), `std::sync::Weak`s and the mod's own structs and enums of them, by value (`move`). A `Cell`, `RefCell` or `Rc` is refused as rustc refuses it (`error[E0277]`: Bevy's systems are `Send + Sync`). A closure borrowing a local is `error[E0373]`, one holding a reference to a local `error[E0597]`, and one consuming its captures `error[E0525]` (Bevy takes an `FnMut`), as rustc says.
- **Each closure is its own system:** two closures count apart. One that `plugin` could add more than once (in a loop, or in a helper called twice) is refused: Bevy adds a system per call, each with captures of its own, while Oxeon reads `plugin`'s registrations once. Under an `if` or `match` it's added at most once and allowed; if its `add_systems` didn't run, the system fails, saying so.
- **How much and hot reload:** as for `Local<T>`: counted toward the mod's 16 MiB, kept as the last call that didn't fail left them, and started again from the new `plugin` when the mod reloads.
- **`impl Drop`:** a captured value with an `impl Drop` is dropped in the mod when the system goes, as a `Local<T>`'s is: when the mod unloads or reloads, in the order the closure captured the values, before the closure's own `Local`s, as Bevy drops them.

## Time

`Res<Time>` gives `delta_secs()` (seconds since the previous frame) and `elapsed_secs()`.

## The game's methods

A game can give mods methods of its resources: Rust functions of its own, which a mod calls as Rust code does. This is how a game lets mods read the keyboard, through Bevy's `ButtonInput<KeyCode>`:

```rust
app.expose_method_to_mods("pressed", &["input"], |keys: &ButtonInput<KeyCode>, input: KeyCode| {
    keys.pressed(input)
})
.expose_method_to_mods("just_pressed", &["input"], |keys: &ButtonInput<KeyCode>, input: KeyCode| {
    keys.just_pressed(input)
});
```

```oxeon
fn steer(keys: Res<ButtonInput<KeyCode>>, mut q: Query<&mut Transform, With<Health>>) {
    for mut t in &mut q {
        if keys.pressed(KeyCode::ArrowLeft) {
            t.translation.x -= 2.0;
        }
        if keys.just_pressed(KeyCode::Space) {
            t.translation.y += 10.0;
        }
    }
}
```

- **What a method takes:** up to four arguments, each a type that crosses as a field does (numbers, `bool`, `char`, `String`, structs and enums of those, `Option`s and `Vec`s). It gives back `()`, a number, `bool` or `char`. `params` names the arguments. The bindings declare each method in an `impl` of its resource's type (`impl ButtonInput<KeyCode> { pub fn pressed(&self, input: KeyCode) -> bool }`), and the types its arguments use (`KeyCode`).
- **Which systems may call one:** a system that takes `Res<R>` (or `ResMut<R>`), so Bevy schedules it as reading `R`. Called from another system, the call fails.
- **What it sees:** a copy of `R` made when the system's call starts, kept while `R` doesn't change, so `R` must be `Clone`. A resource the game also exposes as data, taken by `ResMut`, could have been changed by the mod before the call, so calling its methods fails: take `Res`.
- **Checked when the mod loads:** a method the game doesn't have, or one called with other arguments or another result (a mod compiled against another version of the game's bindings), fails the load.
- **Bevy's keyboard and mouse:** a game that calls `expose_bevy_to_mods()` gives these three (`pressed`, `just_pressed`, `just_released`) on `ButtonInput<KeyCode>` and `ButtonInput<MouseButton>` without writing them (see [ECS components](/docs/latest/ecs-components/)). A method it gives again replaces Bevy's.
- **The game's code runs inside the mod's call.** It isn't sandboxed (it's the game's, as in a Rust system), and its time isn't counted in the mod's fuel. Only the arguments' bytes come from the mod, read as fields are.
- **A method that panics** (on an index the mod passed, past the end, say) fails the mod's call, its error naming the method and the panic's message, reported as the game's `ModFailurePolicy` says, and the game goes on; the copy of `R` it ran on is dropped. A game built with `panic = "abort"` still ends, so a method should check what it's given.

## Messages

`MessageWriter<M>` sends and `MessageReader<M>` reads. The game's message types need `expose_message_to_mods`; a mod can also declare its own with `#[derive(Message)]`, shared with mods that declare the same type the same way (at the same path in the mod, laid out the same). A mod's own message is never the game's, even with its name (`mine::Hit` beside the game's `Hit`).

```oxeon
fn hurt(q: Query<&Health>, mut hits: MessageWriter<Hit>) {
    for hp in &q {
        if hp.current > 50.0 {
            hits.write(Hit { damage: 5.0 });
        }
    }
}

fn count_hits(mut hits: MessageReader<Hit>, mut score: ResMut<Score>) {
    for hit in hits.read() {
        score.points += hit.damage as u32;
    }
}
```

- **A mod's own message holding `String`s and `Vec`s** (`Option<String>`, `Vec<String>`, structs and enums holding them) works as in Bevy: the host copies the value when the writing call ends, and each reader gets its own copy in its memory, also in another mod that declares the message the same way (a dependency's included).
- **How much:** what a message owns counts toward the writing mod's 16 MiB with its resources and components while Bevy keeps the message (the frame it's written in and the next), then frees. A call writing past it fails and changes nothing; the mod's other systems run on. Its type can't have `impl Drop` (refused, as for components).

## Events and observers

A mod reacts to what the game reports with an observer, as in Bevy: a function whose first parameter is `On<E>`, added with `app.add_observer`. The game gives mods its event types with `expose_event_to_mods`, and triggers them as usual:

```rust
#[derive(Event, Reflect, Clone)]
pub struct Defeated {
    pub points: u32,
}

app.expose_event_to_mods::<Defeated>();
// In one of the game's systems:
commands.trigger(Defeated { points: 10 });
```

```oxeon
fn on_defeated(defeated: On<Defeated>, mut score: ResMut<Score>) {
    score.points += defeated.points;
}

pub fn plugin(app: &mut App) {
    app.add_observer(on_defeated);
}
```

- **When it runs:** each time the game triggers an `E`, when Bevy runs observers (at once for `world.trigger`, when the commands are applied for `commands.trigger`), so the game's systems after that see what it changed, in the same frame. What it changes through its queries and resources is written at once; its commands are applied at the next flush, as a Rust observer's are.
- **What it gets:** `On<E>` derefs to the event (`defeated.points`), and `event()` gives it. The event's fields cross as a message's do (numbers, `bool`, `char`, `String`, structs and enums of those, `Option`s and `Vec`s), as a copy, which the observer only reads (there's no `event_mut` yet). After `On<E>` come any system parameters.
- **Limits and failures:** each call has a system's fuel and time limits, and a failure is reported with the observer's name and handled by the `ModFailurePolicy`, as a system's is. A new version of the mod replaces its observers; unloading it removes them.
- **What's refused:** `On<E>` anywhere but first, a function taking it added with `add_systems`, and a type of the game's it hasn't exposed as an event. Each fails with a report saying so.
- **Events only the game triggers:** `expose_host_event_to_mods::<E>()` gives mods `E` to observe, not to trigger: a mod's `commands.trigger` of it fails the mod's call, so no mod can make the others hear one the game didn't send.
- **Events about entities:** an event holding an `Entity` (Bevy's `EntityEvent`, its target in `entity`, or any other field) gives the mod that `Entity`, which it compares, finds in a query, or passes to `commands.entity(..)`.

### Observing one entity

A system observes one entity as in Rust, with `commands.entity(e).observe(f)` (or `commands.spawn(..).observe(f)`): `f` runs only for the events that target that entity.

```rust
fn setup(mut commands: Commands) {
    commands.spawn(Health { hp: 10.0 }).observe(on_pressed);
}

fn on_pressed(pressed: On<Pressed>, mut tally: ResMut<Tally>) {
    tally.n += 1;
}
```

- **Which events:** those about an entity, as Rust's `observe` takes: the game's exposed `EntityEvent`s (run for the event's target) and Bevy's lifecycle events (`On<Remove<Health>>`, run for that entity's `Health`). The game's plain events and a mod's own (`#[derive(Event)]`) have no target: observing an entity with one is refused, the call failing before any of its commands applies.
- **Which entities:** any in the world, as `insert` and `despawn` reach any (but Bevy's own, see [Commands](/docs/latest/ecs-components/#commands)); one despawned by then is skipped, as Bevy skips a command for a gone entity. The command needs the `commands` capability.
- **How long:** the observer is despawned with the entity, as Bevy's is, and when the mod unloads or reloads (a new version's `Startup` observes anew). Observing an entity twice adds two observers, as in Bevy, and each runs for an event about it: a mod has at most 64 observers on one entity, and 10,000 of entities in all, counting those despawned with their entities no more. A call past either limit fails and changes nothing, reported as any failure (a system observing the same entity each frame, a bug in Rust too, fails within about a second rather than making each event cost more).
- **A closure:** `.observe(move |pressed: On<Pressed>, mut tally: ResMut<Tally>| { seen += pressed.times; .. })` works as in Rust: write each parameter's type, as Bevy needs too. The closure takes what it captures by `move` (one that borrows a local is refused, as rustc refuses it, E0373: the observer outlives the system), and each observer keeps its own copy, read and changed by each event, until it goes with its entity or the mod. It may capture what owns memory: `String`s, `Vec`s, `Box`es, the collections (`HashMap`, `HashSet`, `VecDeque`, `BTreeMap`, `BTreeSet`, `BinaryHeap`), and `Option`s, `Result`s, tuples, arrays and the mod's own structs and enums of them (with plain data: numbers, `bool`, `char`, `Entity`, `Copy` types). Each event's call gets them in the mod's memory as the last call left them (a `Vec` it pushed to has the new elements), and they're dropped once when the observer goes, so a captured value's `Drop` runs then, as in Rust: when the mod's own command despawns the entity, at the start of the next frame when the game does, and when the mod unloads or reloads. The closure must be `FnMut`, as Bevy needs: one that moves out of what it captures is rustc's E0525. A `Cell`, `RefCell` or `Rc` is refused as rustc refuses it (`error[E0277]`: Bevy's observers are `Send + Sync`), unless it's in the mod's own struct with `unsafe impl Send` and `unsafe impl Sync` (no type parameters), which rustc accepts: a `Cell` or `RefCell` there is kept, while an `Rc` there can't be captured, as the host would keep a copy apart from its clones (the compiler warns, and the `observe` fails). An `Arc` of what's `Send + Sync` (a `Mutex`, an `RwLock`, an atomic, plain data) is kept with its clones: closure observers, closure systems and `Local`s holding clones of one share its value across events and frames, a write through one seen through the others, and `Arc::strong_count` counts them all; the value is dropped once, when the last of them goes (an `Arc<Cell<..>>` is rustc's `error[E0277]`, as an `Arc<T>` is `Send` only when `T` is `Send + Sync`). A `std::sync::Weak` of such an `Arc` is kept too: `upgrade()` gives an `Arc` while one is kept somewhere, and `None` once the last is dropped (its value dropped then, as in Rust, though `Weak`s remain); `Weak::new()` points to nothing. Calls of the mod holding `Arc`s run one at a time, so no write is lost; what they share counts against the mod's 16 MiB for what its resources and `Local`s own. A mod's closure observers keep at most 1 MiB of captures in all, counting what their `String`s, `Vec`s and maps hold; a call past it (an `observe`, or an event that grows a captured `Vec` or map) fails and changes nothing. Captures waiting for their `Drop` to run still count. A captured value's `Drop` runs in the mod under its fuel and time limits, and a failure there is reported like a call's. The closure of an `observe` that doesn't apply (its entity gone, or the call's commands refused) is dropped too, as Bevy drops a command's.

### Triggering events

A mod triggers an event as Rust does, with `commands.trigger(..)`: one of the game's exposed events, which the game's observers and the mods' see, or one it declares itself with `#[derive(Event)]`:

```oxeon
#[derive(Event)]
struct Fainted {
    entity: Entity,
}

fn check(mut commands: Commands, q: Query<(Entity, &Health)>) {
    for (e, health) in &q {
        if health.current <= 0.0 {
            commands.trigger(Fainted { entity: e });
        }
    }
}

fn on_fainted(fainted: On<Fainted>, mut commands: Commands, mut score: ResMut<Score>) {
    score.points += 1;
    commands.entity(fainted.entity).despawn();
}

pub fn plugin(app: &mut App) {
    app.add_systems(Update, check);
    app.add_observer(on_fainted);
}
```

- **When its observers run:** when the system's commands are applied, in order with them (an entity spawned before the trigger is there), as in Rust.
- **Who hears a mod's own event:** the observers of every mod that declares the same event the same way (its path in the mod and its layout, all the way down), as for a mod's own messages, so mods can talk to each other. A mod whose `Fainted` is laid out otherwise doesn't hear it. Like a mod's own messages, it may hold `String`s and `Vec`s: copied when the trigger applies, each observer gets its own copy, and what it owns counts toward the triggering mod's 16 MiB until its observers ran (no `impl Drop` on it).
- **A mod's own events are global:** every observer of the event runs, wherever its entity is. They don't propagate, and an `Entity` field is plain data, not a target Bevy routes by (no `EntityEvent` of a mod's own yet).
- **The game's events about entities:** a mod triggers them at any entity in the world, as its `insert` and `despawn` reach any, not only ones it spawned. Every `Entity` in the event must be in the world when it's triggered: one despawned (by the same call's earlier commands, say) or `Entity::PLACEHOLDER` fails the trigger, reported, before any observer runs. The call's commands before it are applied.
- **Limits:** observers triggering events nest at most 64 deep, a loop through the game's observers too (an observer triggering what it observes never ends; Rust's overflows the stack), and so do lifecycle observers whose commands set off what they observe (`On<Add<T>>` spawning a `T`): a call 64 deep that spawns, inserts, despawns, observes or sets a resource fails, and mods together trigger at most 10,000 events a frame. The limit counts triggers, not the work their observers do (each observer call has its own fuel). The call past either limit fails and changes nothing, reported as any failure.
- **What's refused:** triggering a type of the game's it hasn't exposed as an event (a component, say), and triggering from `plugin`, which has no `Commands` (a mod triggers from its systems and observers). Each fails, saying so.

### Lifecycle events

Bevy's lifecycle events need nothing from the game: a mod observes a component being added, inserted, replaced or removed, or its entity despawned, for any component it can query, the game's or its own:

```oxeon
fn on_add(add: On<Add<Health>>, mut q: Query<(Entity, &mut Health)>) {
    for (e, mut h) in &mut q {
        if e == add.entity {
            h.current = h.max;
        }
    }
}

pub fn plugin(app: &mut App) {
    app.add_observer(on_add);
}
```

- `Add<T>`, `Insert<T>`, `Discard<T>`, `Remove<T>` and `Despawn<T>` run when Bevy's do, with Bevy's order (`Add` before `Insert`; `Discard`, `Remove` and `Despawn` while the component is still there). `T` may be a tuple, `Add<(A, B)>`, which runs for either, but not the empty one: a mod's `On<Add<()>>` is refused when it loads, as it would run for every component of every entity.
- `add.entity` is the entity it's about. In Rust, `On<Add<T>>` derefs to `AddEvent`; in Oxeon to `Add<T>`, which holds the same `entity`.
- A mod's observers are there before its `Startup` systems run, as a Rust plugin's are, so they see what those spawn.
- A tuple a mod spawns or inserts (`commands.spawn((A, B))`, `.insert((A, B))`) goes in as one bundle, as in Rust: an observer of `Add<(A, B)>` runs once for it, and an observer of `Add<A>` sees the `B` added with it. Inserts one after another (`.insert(A).insert(B)`) stay apart, as in Rust. A bundle holding a component twice fails the call, where Bevy panics.
