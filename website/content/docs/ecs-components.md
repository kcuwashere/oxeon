# ECS components

> Using the game's components in a mod, declaring a mod's own components, and spawning, inserting and despawning with Commands.

## The game's components

A mod uses the components the game exposes (`app.expose_to_mods::<Health>()`) by name, without declaring them. The compiler gets their definitions from the game's type registry, so a mod is type-checked against the real fields:

```oxeon
fn heal(mut q: Query<&mut Health>) {
    for mut hp in &mut q {
        hp.current = hp.max;
    }
}
```

Exposed components need `#[derive(Reflect)]` and `#[reflect(Component)]`. Their fields must be numbers, `bool`, `char`, `String`s, structs and enums of those, or `Option`s and `Vec`s of any of them, like `Transform` (with `Vec3` and `Quat`) or an inventory's `items: Vec<Item>`. Enums the fields use are declared for mods too, with the game's variants, so a mod matches on them and sets them; a game's enum isn't a component of its own.

A `Handle<A>` field (a sprite's `Handle<Image>`) is a handle in the mod too, and its asset type `A` is declared for mods. A system that takes `Res<AssetServer>` loads more from the game's assets folder, as in Rust:

```oxeon
fn dress(mut q: Query<&mut Badge>, assets: Res<AssetServer>) {
    for mut badge in &mut q {
        if badge.picture == Handle::default() {
            badge.picture = assets.load("badges/gold.png");
        }
    }
}
```

The mod holds a number for each handle; the host keeps the handles themselves, and gives a handle back only as the one the mod was given or loaded, of the same asset type. The same path gives an equal handle (`assets.load("a.png")` equals the game's handle for `a.png`). `load` needs the `assets` capability, loads only asset types the exposed types hold handles to, and only from the game's asset folders: a path with `..` out of them, an absolute path or another asset source (`http://..`) fails the system. A mod's own components and resources can hold handles too, and keep them across a hot reload.

The game's types are under `bevy` too, as a Bevy plugin's code names them: `use bevy::prelude::*;`, `use bevy::prelude::Health;` and `bevy::math::Vec3::ZERO` reach the same definitions as the bare names. A path to what the game doesn't expose is an error in the mod (`use bevy::prelude::Nope;` is E0432, unresolved import), as `rustc` would give in the game.

## A mod's own components

A struct with `#[derive(Component)]` is a component. It becomes a Bevy component named after the mod (`mods/regen.ox::Shield`), stored as the mod lays it out. The same struct with the same fields in a new version of the mod (after a hot reload) is the same component, so its data stays.

```oxeon
#[derive(Component)]
struct Shield {
    strength: f32,
}

fn protect(mut commands: Commands, q: Query<(Entity, &Health), Without<Shield>>) {
    for (e, hp) in &q {
        if hp.current < hp.max * 0.25 {
            commands.entity(e).insert(Shield { strength: 50.0 });
        }
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Update, protect);
}
```

Only the mod that declares a component sees it.

## Commands

`Commands` queues changes, applied after the system returns, in order, as in Bevy:

| Call | Does |
|---|---|
| `commands.spawn(component)`, `spawn((a, b))` | Spawns an entity with a component or a tuple of them; returns `EntityCommands` |
| `.id()` | The new entity, usable at once (in components, queries next frame) |
| `commands.entity(e).insert(component)` | Adds or replaces components |
| `commands.entity(e).despawn()` | Removes the entity |

```oxeon
#[derive(Component)]
struct Follows {
    target: Entity,
}

fn spawn_pair(mut commands: Commands) {
    let leader = commands.spawn(Health { current: 10.0, max: 10.0 }).id();
    commands.spawn((Health { current: 5.0, max: 5.0 }, Follows { target: leader }));
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, spawn_pair);
}
```

An entity spawned and stored in the same system run (`target: leader` above) gets its real id when the commands are applied.

## Not yet

Components whose fields are enums, `Vec`s, strings or references; removing a single component; relationships and hooks.
