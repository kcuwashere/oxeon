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
