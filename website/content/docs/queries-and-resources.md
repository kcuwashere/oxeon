# Queries and resources

> Queries with filters, the game's resources and a mod's own resources, Time, and messages between the game and mods.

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

Filters: `With<T>`, `Without<T>`, `Changed<T>` and `Added<T>`, alone or in a tuple (`(With<A>, Without<B>)`). `Changed` and `Added` are tracked per mod system, as Bevy tracks them per system. Iterate with `for x in &q` or `for x in &mut q` (also `q.iter()` and `q.iter_mut()`).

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

## Time

`Res<Time>` gives `delta_secs()` (seconds since the previous frame) and `elapsed_secs()`.

## Messages

`MessageWriter<M>` sends and `MessageReader<M>` reads. The game's message types need `expose_message_to_mods`; a mod can also declare its own with `#[derive(Message)]`, shared with mods that declare the same type the same way.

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
