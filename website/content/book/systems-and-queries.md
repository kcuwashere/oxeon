# Systems and queries

> Systems as plain functions, schedules and ordering, and queries over the game's entities with filters.

## Systems

A system is an ordinary function. Its parameters say what it needs from the game: entities with certain components, a resource, the time. The game passes those in each time the system runs.

```oxeon
fn report(q: Query<&Health>) {
    let mut low = 0;
    for hp in &q {
        if hp.current < hp.max * 0.25 {
            low += 1;
        }
    }
    if low > 0 {
        warn!("{low} units are low on health");
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Update, report);
}
```

## Schedules and order

`add_systems` takes a **schedule** and the systems to run in it. `Startup` systems run once, when the mod loads. `Update` systems run every frame.

```oxeon
fn hello() {
    info!("mod loaded");
}

fn heal(mut q: Query<&mut Health>) {
    for mut hp in &mut q {
        hp.current = (hp.current + 0.1).min(hp.max);
    }
}

fn clamp(mut q: Query<&mut Health>) {
    for mut hp in &mut q {
        hp.current = hp.current.max(0.0);
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, hello);
    app.add_systems(Update, (heal, clamp).chain());
}
```

A tuple registers several systems at once. `.chain()` runs them in the order written, so `clamp` always sees what `heal` did. Without it, Bevy may run them in either order, or at the same time when they use different data: mod systems run in parallel, as Rust systems do.

A system can also be a closure, as in Bevy. What it captures stays its own from one frame to the next, so this one counts 1, 2, 3:

```oxeon
pub fn plugin(app: &mut App) {
    let mut frames = 0u32;
    app.add_systems(Update, move || {
        frames += 1;
        println!("frame {frames}");
    });
}
```

## Queries

`Query<D>` gives the entities that have the components `D` names. `D` is one component or a tuple of them:

| Query | Gives, for each matching entity |
|---|---|
| `Query<&Health>` | Its `Health`, to read |
| `Query<&mut Health>` | Its `Health`, to change |
| `Query<(&mut Health, &Regen)>` | Both, for entities that have both |
| `Query<(Entity, &Health)>` | Its id too |

Loop over a query with `for x in &q`, or `for x in &mut q` when it has `&mut` items. A tuple query gives tuples, which a pattern takes apart:

```oxeon
fn regen(time: Res<Time>, mut q: Query<(Entity, &mut Health, &Regen)>) {
    for (e, mut hp, regen) in &mut q {
        hp.current += regen.per_sec * time.delta_secs();
        if hp.current >= hp.max {
            hp.current = hp.max;
            debug!("{e:?} is fully healed");
        }
    }
}
```

What a system changes through `&mut` is written back to the game when the system returns.

## Filters

A second type parameter filters the entities, without giving their components:

| Filter | Keeps entities that |
|---|---|
| `With<T>` | Have a `T` |
| `Without<T>` | Don't have a `T` |
| `Changed<T>` | Had their `T` changed since this system last ran |
| `Added<T>` | Got a `T` since this system last ran |

Several filters go in a tuple, and all of them must hold:

```oxeon
fn no_regen(q: Query<&Health, (Without<Regen>, Changed<Health>)>) {
    for hp in &q {
        info!("a unit without regen is at {}", hp.current);
    }
}
```

## Time

`Res<Time>` gives the game's clock: `delta_secs()` is the time since the previous frame, in seconds, and `elapsed_secs()` the time since the game started. Multiplying a speed by `delta_secs()`, as `regen` does, makes it the same at any frame rate.

## Summary

- A system is a function. Its parameters, such as `Query`, `Res` and `Commands`, are what it needs.
- `app.add_systems(Startup or Update, systems)` registers systems. `.chain()` orders them.
- `Query<D, F>` loops over entities with the components in `D` that pass the filters in `F`.

The reference is [ECS systems](/docs/latest/ecs-systems/) and [Queries and resources](/docs/latest/queries-and-resources/).
