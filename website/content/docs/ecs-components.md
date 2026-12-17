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

Not yet: `Visibility` (an enum, which can't be a component of its own yet), conversions between color spaces (`to_srgba`) and Bevy's CSS palettes.

## Bevy UI

With Bevy's UI plugin in the game, `expose_bevy_to_mods` gives mods Bevy UI too, so a mod builds a panel as a Bevy system does (a host that wants its mods to have Bevy UI alone, without the keyboard, the mouse, `Transform`, `Sprite`, `Camera2d` or `Text2d`, as the editor gives its plugins, calls `expose_bevy_ui_to_mods` instead):

- the components `Node`, `Text`, `TextFont` (its `font`, a `FontSource`; `font_size`, a `FontSize`; and `weight`), `ImageNode`, `BackgroundColor` and `BorderColor`, `TextColor`, `ChildOf`, which puts an entity under another, and `Children`, an entity's children in order;
- images in nodes: `ImageNode::new(assets.load("icon.png"))`, `ImageNode::solid_color`, `with_color`, `with_flip_x`, `with_rect`, `with_mode` (`NodeImageMode::Stretch`, `Sliced`, `Tiled { .. }`), as in Bevy; `ImageNode::default()` holds Bevy UI's transparent image, as Bevy's does, so it compares equal to the game's default node's;
- fonts: `TextFont::from(assets.load::<Font>("fonts/bold.ttf"))`, `with_font`, `with_family("Fira Sans")`, `TextFont::from("Arial, sans-serif")`, `TextFont::from(GenericFontFamily::Monospace)`, `font: FontSource::Family("Fira Sans".into())`, or a list of fonts, `FontSource::List(vec![..])` or `FontSource::list([..])`, lists in lists too (a value crossing between the game and a mod nests no more than 16 lists deep: a deeper one fails the call, naming the field); a family name is a `String` in the mod (Bevy's `SmolStr`). Loading a font or an image needs the `assets` capability, as any load does;
- the types `Node`'s fields use (`Val`, `UiRect`, `BorderRadius`, `FlexDirection`, `JustifyContent`, `AlignItems`, `Display`, `PositionType`, `Overflow`, ...), with Bevy's constructors (`UiRect::all`, `UiRect::axes`, `BorderColor::all`, `Text::new`, `Val::ZERO`) and its functions `px`, `percent`, `vw`, `vh`, `em` and `rem`;
- Bevy's defaults: each type's `Default` is written from Bevy's own value when the game starts, so `Node { width: px(240), ..default() }` is the node Rust builds (`flex_shrink` 1, `Val::Auto` sizes).

```oxeon
#[derive(Component)]
struct Counter;

fn setup(mut commands: Commands) {
    let panel = commands
        .spawn((
            Node {
                width: px(240),
                flex_direction: FlexDirection::Column,
                padding: UiRect::all(px(8)),
                row_gap: px(4),
                ..default()
            },
            BackgroundColor(Color::srgb(0.1, 0.1, 0.15)),
            BorderColor::all(Color::WHITE),
        ))
        .id();
    commands.spawn((Text::new("Inspector"), ChildOf(panel)));
    commands.spawn((Counter, Text::new("0"), ChildOf(panel)));
}

fn count(mut texts: Query<&mut Text, With<Counter>>) {
    for mut text in &mut texts {
        let n: u32 = text.parse().unwrap_or(0);
        **text = format!("{}", n + 1);
    }
}
```

The components Bevy requires come with them (a `Text` gets its `Node`, `TextFont`, ...), and Bevy lays the nodes out. `ChildOf` is immutable in Bevy, so a query can't take `&mut ChildOf` (the mod doesn't load, as rustc wouldn't compile it): insert a new one to move a node. A `ChildOf` naming the entity itself or one that's gone is removed, as Bevy does (with Bevy's warning); one that would make an entity its own ancestor (A under B, B under A) is refused: the system's call fails with a mod error and changes nothing, and the game keeps running. A mod can put any entity it can name under another, the game's too, as it can despawn any (but Bevy's own, see [Commands](#commands)).

### Children

Children are spawned under an entity as in Bevy: with `children!` in its bundle, or with `with_children` and `with_child` on its `EntityCommands`. Both give each child its `ChildOf`, and Bevy keeps them in the order they're spawned:

```oxeon
fn setup(mut commands: Commands) {
    commands
        .spawn((
            Node { flex_direction: FlexDirection::Column, ..default() },
            children![
                (Text::new("Inspector"), TextFont::from_font_size(24.0)),
                Text::new("Entities"),
            ],
        ))
        .with_children(|panel| {
            panel.spawn((Node::default(), children![Text::new("A row")]));
        })
        .with_child(Text::new("Last"));
}

fn list(panels: Query<&Children, With<Node>>, texts: Query<&Text>) {
    for children in &panels {
        for child in children.iter() {
            if let Ok(text) = texts.get(child) {
                info!("{} (of {})", text.as_str(), children.len());
            }
        }
    }
}
```

As in Bevy, inserting `children!` into an entity replaces its `Children`: the children it had lose their `ChildOf` (they aren't despawned). `Children` can be read, not changed: its entities change with the `ChildOf`s that point at it.

### Buttons

With Bevy's `ui` feature (Bevy UI's widgets, `bevy_ui_widgets`), `expose_bevy_to_mods` gives mods `Button` and its press, the `Activate` event, which Bevy's button triggers when it's clicked (or pressed with Enter or Space while focused). A mod hears a press with an observer of the button, or of every press, as a Bevy app does, and finds the pressed node with `Query::get`:

```oxeon
use bevy::ui_widgets::{Activate, Button};

fn setup(mut commands: Commands) {
    commands
        .spawn((Button, Node { width: px(80), ..default() }, Text::new("Add")))
        .observe(on_press);
}

fn on_press(press: On<Activate>, mut buttons: Query<&mut Node, With<Button>>) {
    if let Ok(mut node) = buttons.get_mut(press.entity) {
        node.width = px(120);
    }
}
```

Bevy runs the observers of every press before the button's own, and so do mods. The plugin's `ui` feature (on by default) is what gives them; without it, the plugin doesn't depend on Bevy UI's widgets.

A grid is built as in Bevy: `display: Display::Grid` with `grid_template_columns: vec![GridTrack::px(40.0), GridTrack::flex(1.0)]`, `grid_template_rows: RepeatedGridTrack::fr(3, 1.0)`, `grid_row: GridPlacement::span(2)`, and the rest of Bevy's constructors (`GridTrack::minmax`, `RepeatedGridTrack::repeat_many`, `GridPlacement::start_end`, ...). Their fields are private, as in Bevy; `GridPlacement::get_start` and the others read them, and a zero line or span panics with Bevy's message.

Not yet: scrolling, and the other widgets (checkboxes, sliders, ...). Bevy 0.20's own `bevy_ui::Button` and `Interaction` are deprecated, and mods don't get them.

## A mod's own components

A struct with `#[derive(Component)]` is a component. It becomes a Bevy component named after the mod and the struct's path in it (`mods/regen.ox::Shield`, `mods/regen.ox::enemy::Shield` for one in `mod enemy`), stored as the mod lays it out. The same struct with the same fields in a new version of the mod (after a hot reload) is the same component, so its data stays.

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

Only the mod that declares a component sees it. A mod's own type is its own whatever its name, as in Rust: a `mine::Health` it declares beside the game's `Health` is another component (another resource, message or event, for those), which the game's systems don't see and which a `Query<&Health>` doesn't match. Declared at the mod's root, its `Health` shadows the game's, as a module's own item shadows what `use bevy::prelude::*;` brings in: there `Health` is the mod's, and `bevy::prelude::Health` the game's. Importing the game's beside it (`use crate::Health;`) is an error, as in Rust (E0255).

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

Bevy's own entities are out of a mod's reach: the entities Bevy keeps resources on, observers (the game's and other mods'), registered systems, windows, monitors, pointers (`PointerId`) and gamepads. A mod's queries don't list them, and `insert`, `despawn` and `observe` on one (named by `Entity::from_bits`, say) do nothing, as on an entity that's gone. Putting an entity under one (`ChildOf`) or holding one in a component or an event (in a field, an `Option` or a `Vec`) fails the call, which changes nothing. The game's own entities stay the mod's to change and despawn.

## Not yet

Components whose fields are references, `Box`es or collections other than `Vec`; an enum as a component of its own; removing a single component; relationships and hooks.
