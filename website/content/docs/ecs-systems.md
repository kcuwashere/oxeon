# ECS systems

> Writing systems as ordinary functions, registering them in the plugin function, schedules, ordering, and what a system can take as parameters.

## The plugin function

Every mod has `pub fn plugin(app: &mut App)`, the same shape as a Bevy plugin function. It registers the mod's systems, and adds its resources:

```oxeon
#[derive(Resource, Default)]
struct Ticks {
    n: u32,
}

fn setup(mut commands: Commands) {
    commands.spawn(Health { current: 1.0, max: 10.0 });
}

fn tick(mut ticks: ResMut<Ticks>) {
    ticks.n += 1;
}

fn regen(time: Res<Time>, mut q: Query<&mut Health>) {
    for mut hp in &mut q {
        hp.current = (hp.current + time.delta_secs()).min(hp.max);
    }
}

pub fn plugin(app: &mut App) {
    app.init_resource::<Ticks>();
    app.add_systems(Startup, setup);
    app.add_systems(Update, (tick, regen).chain());
}
```

`add_systems` takes one system, a tuple of them, or `(a, b).chain()` to run them in order. A system can be a closure too (`app.add_systems(Update, move || ..)`), keeping what it captures from one run to the next (see [closures as systems](/docs/latest/queries-and-resources/#closures-as-systems)). `Startup` systems run once each time the mod loads; `Update` systems run every frame. A system can be in a module and named by any path that reaches it, as in Rust: `enemies::chase`, `self::`, `crate::` or `super::` paths, or a name brought in by `use` (renamed, or `use`d inside `plugin`), alone, in tuples or in `before`/`after`; and `plugin` can call other functions that take the `App` to add theirs (`setup(app)`, `spawn_waves(3, app)`, `Self::setup(app)` in an `impl`, or a dependency's `common::plugin(app)`), as in a Rust app. It can add plugins too, as Bevy's `App` does: a type implementing `Plugin` (`app.add_plugins(EnemyPlugin)`, `app.add_plugins(Waves { count: 3 })`), a function taking the `App` (`app.add_plugins(common::plugin)`), or a tuple of these; each plugin's `build` runs inside `add_plugins`, so what it adds comes before what follows the call, and a plugin added twice is refused, as Bevy panics. As in Bevy, a plugin is told apart by its whole type (`Wrapper<u32>` and `Wrapper<bool>` are two plugins), and one whose `is_unique` returns the constant `false` can be added again (any other `is_unique` is taken as unique). Those calls are read before the mod runs, so each registration (`add_systems`, `add_observer`, `add_plugins`) is made once: one under `if`, `match` or in a loop counts as made once, whatever the condition and however often the loop runs, and a function called twice adds what it adds once. Bevy would make each registration every time the call runs, so each such call gets a warning (`plugin_registered_once`). A plugin chosen only when `plugin` runs (a `dyn Plugin`, a type parameter, a function pointer, a closure in a variable) can't be followed, so what it adds isn't known: the mod is refused, naming the call, rather than losing those systems. A system added to two schedules (`Startup` and `Update`) runs in both, and one added twice to a schedule runs twice, as two systems (each with `Local`s of its own), as in Bevy; so does an observer added twice with `add_observer`. As in Bevy, two such instances that change the same data get the ambiguity warning unless chained (`(heal, heal).chain()`), and a `before`/`after` naming a function added more than once to that schedule is refused, as Bevy refuses it when the schedule is built.

```oxeon
#[derive(Resource)]
struct WaveCount(u32);

fn spawn_wave(waves: Res<WaveCount>) {}
fn chase(waves: Res<WaveCount>) {}

mod common {
    use super::*;

    pub fn plugin(app: &mut App) {
        app.add_systems(Startup, super::spawn_wave);
    }
}

struct Waves {
    count: u32,
}

impl Plugin for Waves {
    fn build(&self, app: &mut App) {
        app.insert_resource(WaveCount(self.count));
        Self::schedule(app);
    }
}

impl Waves {
    fn schedule(app: &mut App) {
        app.add_systems(Update, spawn_wave);
    }
}

pub fn plugin(app: &mut App) {
    app.add_plugins((Waves { count: 3 }, common::plugin))
        .add_systems(Update, chase);
}
```

A mod's systems are Bevy systems. Bevy runs each one in parallel with every system whose data it doesn't conflict with: the game's, other mods', and the mod's own. Its parameters say what data it uses, as for a Rust system. They're ordered as Bevy orders them: `(a, b).chain()`, `a.before(b)` and `a.after(b)`. Two systems with no order between them may run in either order, or at the same time, so a system that needs to see what another did (including what it spawned or the messages it sent) is ordered after it, usually with `.chain()`. Two systems of a mod that use the same data, one of them changing it, with no order between them get a warning saying so, as Bevy's ambiguity detection gives for a game: order them, or they may see each other's changes one frame and not the next. An order with a cycle is a warning, and then none of the order is kept. Within one system, Bevy refuses parameters that reach the same data with one of them changing it (`Query<&mut Text>` and `Query<&Text>`, `ResMut<Score>` and `Res<Score>`, a `MessageReader` and a `MessageWriter` of one message, `Changed<T>` beside a `&mut T` query), panicking when it starts the system (error[B0001], B0002); such a system or observer isn't compiled, with a note naming the two parameters, so it never reaches the game. Queries kept apart by `With<A>` and `Without<A>` are fine, as in Bevy.

Systems can go in `Update`, `PreUpdate`, `PostUpdate`, `Last`, and `FixedUpdate` (with `FixedPreUpdate` and `FixedPostUpdate`). `Startup` systems run when the mod loads, before its first frame. Every mod system is in the `ModSystems` set, so a game can order all mods against its own systems: `app.configure_sets(Update, ModSystems.after(Movement))`.

A system's changes to components and resources take effect when it returns, as a Rust system's do. Its commands and messages are applied at the next sync point, together, as Bevy applies commands. If the call fails, none of it happens.

## System parameters

| Parameter | Gives |
|---|---|
| `Query<&T>`, `Query<&mut T>`, `Query<(Entity, &A, &mut B), F>` | Matching entities' components (see [Queries and resources](/docs/latest/queries-and-resources/)) |
| `Res<T>`, `ResMut<T>` | A resource: the game's (exposed) or the mod's own |
| `Res<Time>` | `delta_secs()` and `elapsed_secs()` |
| `Res<R>` with the game's methods | `keys.pressed(KeyCode::ArrowLeft)`: methods the game gives the resource (see [Queries and resources](/docs/latest/queries-and-resources/)) |
| `Commands` | Spawn, insert and despawn |
| `MessageReader<M>`, `MessageWriter<M>` | Messages: the game's exposed ones, or the mod's own |

A system can also take no parameters at all.

## Systems that fail

A system can return `Result<(), E>`, as in Bevy, and use `?`. An `Err` is a failure the mod chose, with its own message: the game gets the error's `Display` text in a `ModReport::Failed` (kind `ModFailureKind::Error`). As for any failure, the call changes nothing: unlike in Bevy, what the system did before the `Err` is undone, so a system can't leave its work half done. What happens next is the game's [failure policy](/docs/latest/sandbox/#when-a-mod-fails): by default, the mod is disabled (not the game panicking, as for a panic), and it doesn't run again until it's reloaded. A system that wants to keep part of its work returns `Ok` and logs the problem.

```oxeon
use std::fmt;

struct TooLow {
    hp: f32,
}

impl fmt::Display for TooLow {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "health {} is too low", self.hp)
    }
}

fn check(hp: f32) -> Result<f32, TooLow> {
    if hp < 1.0 { Err(TooLow { hp }) } else { Ok(hp) }
}

fn drain(mut q: Query<&mut Health>) -> Result<(), TooLow> {
    for mut h in &mut q {
        h.current = check(h.current - 0.5)?;
    }
    Ok(())
}

pub fn plugin(app: &mut App) {
    app.add_systems(Update, drain);
}
```

The error type is anything with `Display`: a `String`, `&str`, or your own type with `impl fmt::Display`.

Bevy's own `Result`, from `use bevy::prelude::*`, is `Result<(), BevyError>`: `-> Result` holds any error. `?` converts one (anything with `std::error::Error`, such as a failed `parse`), `"text".into()` makes one, and the game gets the error's own message. `Result<T>` is `Result<T, BevyError>`, and `Result<T, E>` is as usual.

```oxeon
use bevy::prelude::*;

fn rate(text: &str) -> Result<f32> {
    let r: f32 = text.parse()?;
    if r < 0.0 {
        return Err("negative rate".into());
    }
    Ok(r)
}

fn heal(mut q: Query<&mut Health>) -> Result {
    let r = rate("0.5")?;
    for mut h in &mut q {
        h.current += r;
    }
    Ok(())
}
```

## How systems run

Each frame, the plugin copies what a system asks for into the mod's memory, calls it with a fresh fuel budget, then writes back what it took as `&mut` (only values that changed, so `Changed` filters stay accurate), sends its messages and applies its commands. A call that fails (a panic, an `Err`, running out of fuel or memory) changes nothing, and the mod's later systems don't run that frame. By default a panic panics the game, as a panic in its own systems would, and any other failure disables the mod; the game's [failure policy](/docs/latest/sandbox/#when-a-mod-fails) can choose otherwise.

## Not yet

Run conditions (`.run_if(..)` is accepted but ignored) and a mod's own system sets (`.in_set(..)` and `configure_sets`, which don't order anything yet) are planned.
