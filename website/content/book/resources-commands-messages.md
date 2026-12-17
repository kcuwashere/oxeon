# Resources, commands and messages

> A mod's own components and resources, spawning and despawning with Commands, and messages between the game and mods.

## A mod's own components

A mod isn't limited to the game's components. A struct with `#[derive(Component)]` is a component of the mod's own. The mod can add it to any entity, the game's or its own:

```oxeon
#[derive(Component)]
struct Poisoned {
    per_sec: f32,
}

fn poison(time: Res<Time>, mut q: Query<(&mut Health, &Poisoned)>) {
    for (mut hp, p) in &mut q {
        hp.current -= p.per_sec * time.delta_secs();
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Update, poison);
}
```

Only the mod that declares a component sees it. Its fields can be numbers, `bool`, `char`, `Entity`, `String`s, `Vec`s, structs and enums of those, and `Option`s of them; the host keeps what they own between calls, up to 16 MiB a mod with its resources.

## Commands

A system can't add an entity or a component while it runs, because it's in the middle of looking at them. It queues the change with `Commands`, and the change is applied when the system returns:

| Call | Does |
|---|---|
| `commands.spawn(component)` or `spawn((a, b))` | Spawns an entity with those components |
| `.id()` | Gives the new entity's id |
| `commands.entity(e).insert(component)` | Adds a component, or replaces it |
| `commands.entity(e).despawn()` | Removes the entity |

```oxeon
#[derive(Component)]
struct Poisoned {
    per_sec: f32,
}

fn spread(mut commands: Commands, q: Query<(Entity, &Health), Without<Poisoned>>) {
    for (e, hp) in &q {
        if hp.current < 20.0 {
            commands.entity(e).insert(Poisoned { per_sec: 1.0 });
        }
    }
}

fn spawn_enemies(mut commands: Commands) {
    for _ in 0..3 {
        commands.spawn((Health { current: 30.0, max: 30.0 }, Poisoned { per_sec: 0.5 }));
    }
}

fn remove_dead(mut commands: Commands, q: Query<(Entity, &Health)>) {
    for (e, hp) in &q {
        if hp.current <= 0.0 {
            commands.entity(e).despawn();
        }
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, spawn_enemies);
    app.add_systems(Update, (spread, remove_dead));
}
```

## Resources

A **resource** is a single value shared by systems, rather than one per entity: a score, settings, a timer. `Res<T>` reads one and `ResMut<T>` changes it. `Score` is the game's resource. A mod declares its own with `#[derive(Resource)]` and adds it in `plugin`:

```oxeon
#[derive(Resource, Default)]
struct Kills {
    count: u32,
}

#[derive(Resource)]
struct Bounty {
    points: u32,
}

fn reward(
    mut commands: Commands,
    q: Query<(Entity, &Health)>,
    mut kills: ResMut<Kills>,
    bounty: Res<Bounty>,
    mut score: ResMut<Score>,
) {
    for (e, hp) in &q {
        if hp.current <= 0.0 {
            commands.entity(e).despawn();
            kills.count += 1;
            score.points += bounty.points;
        }
    }
}

pub fn plugin(app: &mut App) {
    app.init_resource::<Kills>()
        .insert_resource(Bounty { points: 10 })
        .add_systems(Update, reward);
}
```

`init_resource` starts a resource at its default (all zeros, which is why `Kills` derives `Default`). `insert_resource` gives it a starting value.

State that only one system needs can stay with that system, in a `Local<T>`, as in Bevy: it starts at `T::default()` and keeps what the system leaves in it from frame to frame. Each system (and each time a system is added) has its own. A `T` with an `impl Drop` is dropped when the system goes: when the mod unloads or reloads.

```oxeon
fn waves(mut wave: Local<u32>, mut names: Local<Vec<String>>) {
    *wave += 1;
    names.push(format!("wave {}", *wave));
    println!("{:?}", names.last());
}
```

## The game's methods

Some of the game's resources come with methods the game chose to give mods. Bevy keeps the keyboard's state in a `ButtonInput<KeyCode>` resource, and a game that gives mods its `pressed` and `just_pressed` lets them read keys as a Rust system does:

```oxeon
fn steer(keys: Res<ButtonInput<KeyCode>>, mut q: Query<&mut Transform, With<Health>>) {
    for mut t in &mut q {
        if keys.pressed(KeyCode::ArrowRight) {
            t.translation.x += 2.0;
        }
    }
}
```

A game that calls `expose_bevy_to_mods()` gives these (`pressed`, `just_pressed` and `just_released`, for the keyboard and for the mouse's `ButtonInput<MouseButton>`) without writing them. The method is the game's own Rust code. It runs on the resource as it was when the system started. The system has to take the resource (`Res<ButtonInput<KeyCode>>`) to call its methods.

## Messages

A **message** is something that happened, sent by one system and read by others in the same frame or the next. `MessageWriter<M>` sends and `MessageReader<M>` reads. `Hit` is the game's message, so the game's own Rust systems see what a mod sends, and the other way round:

```oxeon
fn thorns(q: Query<&Health, With<Regen>>, mut hits: MessageWriter<Hit>) {
    for hp in &q {
        if hp.current > hp.max * 0.9 {
            hits.write(Hit { damage: 2.0 });
        }
    }
}

fn score_hits(mut hits: MessageReader<Hit>, mut score: ResMut<Score>) {
    for hit in hits.read() {
        score.points += hit.damage as u32;
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Update, (thorns, score_hits).chain());
}
```

A mod can declare its own message types with `#[derive(Message)]`. Mods that declare the same message the same way share it, so they can talk to each other. A message (and a mod's own event) can hold `String`s and `Vec`s: each reader gets its own copy, and what it owns counts toward the writer's 16 MiB while the message is kept.

## Observers

Some things the game reports as events: it triggers one when it happens, and observers run then, before the game goes on. A mod observes one of the game's events with a function whose first parameter is `On<E>`, added with `app.add_observer`:

```oxeon
fn on_defeated(defeated: On<Defeated>, mut score: ResMut<Score>) {
    score.points += defeated.points;
}

pub fn plugin(app: &mut App) {
    app.add_observer(on_defeated);
}
```

`defeated.points` reads the event's field (`On<E>` derefs to the event). After `On<E>`, an observer takes any system parameters. The game names the events mods may observe ([Queries and resources](/docs/latest/queries-and-resources/) has the details).

Bevy's lifecycle events need nothing from the game: `fn on_add(add: On<Add<Health>>, ..)` runs each time a `Health` is added to an entity, `add.entity`. `Insert`, `Discard`, `Remove` and `Despawn` work the same way, for the game's components and the mod's own.

To hear about one entity only, a system observes it as in Rust: `commands.spawn(Health { hp: 10.0 }).observe(on_remove)` runs `on_remove` for that entity's events (the game's events about an entity, and lifecycle events), and the observer goes when the entity does. A `move` closure works too, keeping its own copy of what it captures from one event to the next, `String`s, `Vec`s, `Box`es and collections (`HashMap`, `VecDeque`, ..) included, and dropping it when the observer goes. Clones of an `Arc` (of a `Mutex`, an atomic, ..) captured by several closures, or kept in a `Local`, share one value, as in Rust: `.observe(move |p: On<Pressed>| { presses += p.times; names.push(format!("{}", p.times)); })`.

A mod triggers events too, with `commands.trigger(..)`: the game's, or its own, declared with `#[derive(Event)]`. Mods that declare the same event the same way hear each other's, as with messages:

```oxeon
#[derive(Event)]
struct Ping {
    n: u32,
}

fn send(mut commands: Commands) {
    commands.trigger(Ping { n: 2 });
}

fn on_ping(ping: On<Ping>, mut score: ResMut<Score>) {
    score.points += ping.n;
}

pub fn plugin(app: &mut App) {
    app.add_systems(Update, send);
    app.add_observer(on_ping);
}
```

## Summary

- `#[derive(Component)]` and `#[derive(Resource)]` declare a mod's own data. Only that mod sees it.
- `Commands` queues spawning, inserting and despawning, applied after the system returns.
- `Res` and `ResMut` read and change resources; `Local<T>` is a system's own state. Methods the game gives a resource (`keys.pressed(..)`) are called on `Res`. `MessageWriter` and `MessageReader` send and read messages.
- An observer (`fn f(e: On<E>, ..)`, added with `app.add_observer(f)`) runs each time the game or a mod triggers an `E`. `commands.trigger(..)` triggers one; `#[derive(Event)]` declares a mod's own.
- `On<Add<T>>` (and `Insert`, `Discard`, `Remove`, `Despawn`) runs when a `T` is added to an entity (and so on): `add.entity`.
