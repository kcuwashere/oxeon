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

`add_systems` takes one system, a tuple of them, or `(a, b).chain()` to run them in order. `Startup` systems run once each time the mod loads; `Update` systems run every frame.

## System parameters

| Parameter | Gives |
|---|---|
| `Query<&T>`, `Query<&mut T>`, `Query<(Entity, &A, &mut B), F>` | Matching entities' components (see [Queries and resources](/docs/latest/queries-and-resources/)) |
| `Res<T>`, `ResMut<T>` | A resource: the game's (exposed) or the mod's own |
| `Res<Time>` | `delta_secs()` and `elapsed_secs()` |
| `Commands` | Spawn, insert and despawn |
| `MessageReader<M>`, `MessageWriter<M>` | Messages: the game's exposed ones, or the mod's own |

A system can also take no parameters at all.

## How systems run

Each frame, the plugin copies what a system asks for into the mod's memory, calls it with a fresh fuel budget, then writes back what it took as `&mut` (only values that changed, so `Changed` filters stay accurate), sends its messages and applies its commands. A system that traps or runs out of fuel disables the mod; the game keeps running. See [Sandbox architecture](/docs/latest/sandbox/).

## Not yet

Schedules other than `Startup` and `Update` (a mod that uses one gets a warning), run conditions (`.run_if(..)` is accepted but ignored), and running mod systems in parallel as real Bevy systems are planned. A mod's systems run one at a time, in order.
