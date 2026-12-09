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

## Bevy's built-ins

A game that calls `app.expose_bevy_to_mods()` gives mods the Bevy types a 2D game uses, with Bevy's names, derives and constructors, so a mod is written as a Bevy system is:

- the components `Transform`, `Sprite`, `Camera2d`, `Text2d` and `TextColor` (each one the game has: Bevy's plugins register them), and the types their fields use: `Color` (an enum of its color spaces, `Srgba`, `LinearRgba`, `Hsla`, ...), `Handle<Image>`, `TextureAtlas`, `Rect`, `SpriteImageMode`, ...;
- Bevy's constructors: `Sprite::from_color`, `Sprite::from_image`, `Sprite::sized`, `Color::srgb`, `Color::srgba_u8`, `Color::hsl` and the other color spaces', `Color::WHITE`, `Srgba::RED`, `Text2d::new`, `Transform::from_xyz`, Bevy's `default()` (`Sprite { flip_x: true, ..default() }`), and `Alpha`'s `alpha` and `with_alpha`;
- the traits Bevy's types derive in Rust (`Sprite` is `Clone`, `Debug`, `Default` and `PartialEq`; `Color` is `Copy` too; `Camera2d` isn't `Debug`, as in Bevy), where the game's own types derive only `Debug`;
- the keyboard and the mouse: `ButtonInput<KeyCode>` and `ButtonInput<MouseButton>` with `pressed`, `just_pressed` and `just_released` (see [Queries and resources](/docs/latest/queries-and-resources/)).

```oxeon
#[derive(Component)]
struct Player;

fn setup(mut commands: Commands) {
    commands.spawn(Camera2d);
    commands.spawn((
        Player,
        Sprite::from_color(Color::srgb(0.2, 0.6, 1.0), Vec2::new(40.0, 20.0)),
        Transform::from_xyz(0.0, -200.0, 0.0),
    ));
    commands.spawn((Text2d::new("Score: 0"), TextColor(Srgba::RED.into())));
}

fn steer(keys: Res<ButtonInput<KeyCode>>, mut players: Query<(&mut Transform, &mut Sprite), With<Player>>) {
    for (mut transform, mut sprite) in &mut players {
        if keys.pressed(KeyCode::ArrowLeft) {
            transform.translation.x -= 10.0;
        }
        if keys.just_pressed(KeyCode::Space) {
            sprite.color = Color::WHITE.with_alpha(0.5);
        }
    }
}
```

A `Camera2d` a mod spawns gets the components Bevy requires with it (`Camera`, ...), as in Rust. Exposing is still the game's choice: without `expose_bevy_to_mods`, a mod sees only what the game exposes itself (exposing `Sprite` with `expose_to_mods::<Sprite>()` gives it with the same constructors). A method the game gives again (its own `pressed` on `ButtonInput<KeyCode>`) replaces Bevy's.

Editors know them without running the game: the language server gives a mod Bevy's built-ins when the game's Rust source calls `expose_bevy_to_mods` or exposes one of these components.

Not yet: `Visibility` (an enum, which can't be a component of its own yet), `TextFont`, conversions between color spaces (`to_srgba`) and Bevy's CSS palettes.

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

Components whose fields are references, `Box`es or collections other than `Vec`; an enum as a component of its own; removing a single component; relationships and hooks.
