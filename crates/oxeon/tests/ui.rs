//! Bevy UI for mods (`expose_bevy_to_mods`): a mod builds a panel of
//! `Node`s and `Text` under one another (`ChildOf`), with Bevy's names,
//! constructors and defaults, and changes it as the game runs.

use bevy_app::{App, TaskPoolPlugin};
use bevy_color::Color;
use bevy_ecs::prelude::*;
use bevy_text::TextColor;
use bevy_ui::widget::Text;
use bevy_ui::{BackgroundColor, BorderColor, FlexDirection, JustifyContent, Node, UiRect, Val};
use oxeon::OxeonBindings;
use oxeon::prelude::*;

/// A game with Bevy UI's types registered, as its plugin registers them.
fn game() -> App {
    game_with(|_| {})
}

/// [`game`], with `more` done to the app before it finishes.
fn game_with(more: impl FnOnce(&mut App)) -> App {
    let mut app = App::new();
    app.add_plugins((
        TaskPoolPlugin::default(),
        bevy_asset::AssetPlugin::default(),
        OxeonPlugin::default(),
    ))
    .register_type::<Node>()
    .register_type::<Text>()
    .register_type::<TextColor>()
    .register_type::<BackgroundColor>()
    .register_type::<BorderColor>()
    .expose_bevy_to_mods();
    more(&mut app);
    app.finish();
    app.cleanup();
    app
}

/// Loads a mod from text; the reports until it loaded or failed.
fn load(app: &mut App, source: &str) -> Vec<ModReport> {
    app.world_mut().write_message(LoadModSource {
        name: "panel.ox".to_owned(),
        source: source.to_owned(),
    });
    let mut seen = Vec::new();
    for _ in 0..5 {
        app.update();
        seen.extend(
            app.world_mut()
                .resource_mut::<bevy_ecs::message::Messages<ModReport>>()
                .drain(),
        );
        if seen.iter().any(|r| {
            matches!(
                r,
                ModReport::Loaded { .. } | ModReport::CompileFailed { .. }
            )
        }) {
            return seen;
        }
    }
    panic!("the mod didn't load: {seen:?}");
}

fn logs(app: &mut App) -> Vec<String> {
    app.world_mut()
        .resource_mut::<bevy_ecs::message::Messages<ModLog>>()
        .drain()
        .map(|l| l.text)
        .collect()
}

fn loaded(reports: &[ModReport]) -> bool {
    reports
        .iter()
        .any(|r| matches!(r, ModReport::Loaded { notes, .. } if notes.is_empty()))
}

const PANEL: &str = r#"
use bevy::prelude::*;

#[derive(Component)]
struct Counter;

#[derive(Component)]
struct Plain;

fn setup(mut commands: Commands) {
    let panel = commands
        .spawn((
            Node {
                width: Val::Px(240.0),
                height: percent(50),
                flex_direction: FlexDirection::Column,
                justify_content: JustifyContent::SpaceBetween,
                padding: UiRect::all(px(8)),
                border: UiRect::bottom(Val::Px(2.0)),
                row_gap: px(4.0),
                ..default()
            },
            BackgroundColor(Color::srgb(0.1, 0.1, 0.15)),
            BorderColor::all(Color::WHITE),
        ))
        .id();
    commands.spawn((Text::new("Inspector"), TextColor(Color::WHITE), ChildOf(panel)));
    commands.spawn((Counter, Text::new("0"), ChildOf(panel)));
    commands.spawn((Plain, Node::default()));
}

fn count(mut texts: Query<&mut Text, With<Counter>>, mut nodes: Query<&mut Node, Without<Text>>) {
    for mut text in &mut texts {
        let n: u32 = text.parse().unwrap_or(0);
        **text = format!("{}", n + 1);
    }
    for mut node in &mut nodes {
        if let Val::Px(w) = node.width {
            node.width = Val::Px(w + 10.0);
        }
    }
}

fn check(texts: Query<(&Text, &ChildOf)>, panels: Query<(Entity, &Node, &BackgroundColor)>) {
    for (text, child_of) in &texts {
        for (panel, node, color) in &panels {
            if panel == child_of.parent() {
                info!("{} in {:?} {:?} {:?}", text.as_str(), node.flex_direction, node.padding.left, color.0 == Color::srgb(0.1, 0.1, 0.15));
            }
        }
    }
    info!("zeros {} {}", Val::Px(0.0) == Val::Percent(0.0), Val::Px(1.0) == Val::Percent(1.0));
    info!("default {:?} {:?} {}", Node::default().width, Node::default().align_items, Node::default().flex_shrink);
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, setup).add_systems(Update, (count, check).chain());
}
"#;

/// A mod builds a panel: a `Node` with a background and a border, and two
/// `Text`s in it. Its values are Bevy's, defaults included, and it changes
/// them each frame.
#[test]
fn a_mod_builds_a_panel() {
    let mut app = game();
    let reports = load(&mut app, PANEL);
    assert!(loaded(&reports), "{reports:?}");
    logs(&mut app);
    app.update();
    let seen = logs(&mut app);
    for line in [
        "zeros true false",
        "default Auto Default 1",
        "Inspector in Column Px(8.0) true",
    ] {
        assert!(seen.iter().any(|l| l == line), "no `{line}` in {seen:?}");
    }

    let world = app.world_mut();
    let mut panels = world.query_filtered::<(Entity, &Node, &BackgroundColor, &BorderColor, &Children), Without<Text>>();
    let (panel, node, background, border, children) = panels.single(world).expect("one panel");
    let width = node.width;
    // Each field the mod left out is Bevy's default (the hidden grid
    // fields too), and what it set is what it wrote.
    assert_eq!(
        *node,
        Node {
            width,
            height: Val::Percent(50.0),
            flex_direction: FlexDirection::Column,
            justify_content: JustifyContent::SpaceBetween,
            padding: UiRect::all(Val::Px(8.0)),
            border: UiRect::bottom(Val::Px(2.0)),
            row_gap: Val::Px(4.0),
            ..Default::default()
        }
    );
    assert_eq!(background.0, Color::srgb(0.1, 0.1, 0.15));
    assert_eq!(*border, BorderColor::all(Color::WHITE));
    let children: Vec<Entity> = children.iter().collect();
    assert_eq!(children.len(), 2);
    let mut texts = world.query::<(&Text, &ChildOf, &Node, &TextColor)>();
    let mut words: Vec<String> = texts
        .iter(world)
        .map(|(text, child_of, _, _)| {
            assert_eq!(child_of.parent(), panel);
            text.0.clone()
        })
        .collect();
    words.sort();
    let count: u32 = words[0].parse().expect("the counter");
    assert_eq!(words[1], "Inspector");
    // `Node::default()`, spawned by the mod, is Bevy's.
    let mut plain = world.query_filtered::<&Node, (Without<Text>, Without<Children>)>();
    let plain = plain.single(world).expect("the plain node").clone();
    assert_eq!(plain, Node::default());

    // A frame later: the counter counts, the panel grows.
    app.update();
    let world = app.world_mut();
    let node = world.get::<Node>(panel).expect("the panel");
    let Val::Px(after) = node.width else {
        panic!("{:?}", node.width)
    };
    let Val::Px(before) = width else {
        panic!("{width:?}")
    };
    assert_eq!(after, before + 10.0);
    let mut texts = world.query::<&Text>();
    assert!(
        texts.iter(world).any(|t| t.0 == (count + 1).to_string()),
        "{count}"
    );
}

/// `ChildOf` is immutable in Bevy: as rustc does, a query can't take
/// `&mut ChildOf`, and the mod doesn't load.
#[test]
fn a_mod_cant_change_child_of_in_place() {
    let mut app = game();
    let reports = load(
        &mut app,
        "use bevy::prelude::*;\n\
         fn move_it(mut q: Query<&mut ChildOf>) { for c in &mut q { let _ = c; } }\n\
         pub fn plugin(app: &mut App) { app.add_systems(Update, move_it); }\n",
    );
    assert!(
        format!("{reports:?}").contains("`ChildOf` is immutable"),
        "{reports:?}"
    );
}

/// Bevy UI's types are declared with Bevy's derives, `Default`s from
/// Bevy's values, and `Node`'s grid fields left out.
#[test]
fn ui_types_are_declared() {
    let app = game();
    let bindings = app.world().resource::<OxeonBindings>();
    let text = &bindings.declarations;
    for name in ["Node", "Text", "BackgroundColor", "BorderColor", "ChildOf"] {
        assert!(bindings.components.contains_key(name), "{name}: {text}");
    }
    for needle in [
        "#[derive(Clone, Debug, PartialEq)]\npub struct Node {",
        "pub struct ChildOf(pub Entity);",
        "impl Default for Node {",
        "flex_shrink: 1.0",
        "impl Default for Val {\n    /// Bevy's default.\n    fn default() -> Val { Val::Auto }\n}",
        "pub fn px<T: ValNum>(value: T) -> Val",
    ] {
        assert!(text.contains(needle), "no `{needle}` in:\n{text}");
    }
    assert!(!text.contains("grid_row"), "{text}");
}

/// A game's component holding an entity.
#[derive(Component, bevy_reflect::Reflect)]
#[reflect(Component)]
struct Target {
    entity: Entity,
    hits: u32,
}

/// An `Entity` field crosses both ways: a mod reads a game component's
/// entity and writes another one back, and spawns one naming an entity it
/// spawned in the same call.
#[test]
fn entity_fields_cross() {
    let mut app = game_with(|app| {
        app.expose_to_mods::<Target>();
    });
    let a = app.world_mut().spawn_empty().id();
    let first = app.world_mut().spawn(Target { entity: a, hits: 0 }).id();
    let reports = load(
        &mut app,
        "use bevy::prelude::*;\n\
         fn aim(mut targets: Query<(Entity, &mut Target)>, mut commands: Commands) {\n\
             for (me, mut t) in &mut targets {\n\
                 if t.hits == 0 {\n\
                     info!(\"was {}\", t.entity == me);\n\
                     t.entity = me;\n\
                     t.hits = 1;\n\
                     let new = commands.spawn(Node::default()).id();\n\
                     commands.spawn(Target { entity: new, hits: 100 });\n\
                 }\n\
             }\n\
         }\n\
         pub fn plugin(app: &mut App) { app.add_systems(Update, aim); }\n",
    );
    assert!(loaded(&reports), "{reports:?}");
    app.update();
    assert!(logs(&mut app).iter().any(|l| l == "was false"));
    let world = app.world_mut();
    let t = world.get::<Target>(first).expect("the first target");
    assert_eq!((t.entity, t.hits), (first, 1));
    let mut q = world.query::<&Target>();
    let spawned = q
        .iter(world)
        .find(|t| t.hits == 100)
        .expect("the new target");
    let node = spawned.entity;
    assert!(world.get::<Node>(node).is_some(), "{node:?}");
}
