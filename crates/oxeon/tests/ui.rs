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
    load_as(app, "panel.ox", source)
}

/// [`load`], naming the mod `name`.
fn load_as(app: &mut App, name: &str, source: &str) -> Vec<ModReport> {
    app.world_mut().write_message(LoadModSource {
        name: name.to_owned(),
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
/// Bevy's values, and the grid's fields private, as in Bevy.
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
    for needle in [
        "pub grid_row: GridPlacement,",
        "pub grid_template_columns: Vec<RepeatedGridTrack>,",
        "pub struct GridPlacement {\n    start: Option<i16>,\n    span: Option<u16>,\n    end: Option<i16>,\n}",
        "pub struct RepeatedGridTrack {\n    repetition: GridTrackRepetition,\n    tracks: Vec<GridTrack>,\n}",
    ] {
        assert!(text.contains(needle), "no `{needle}` in:\n{text}");
    }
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

fn reports(app: &mut App) -> Vec<ModReport> {
    app.world_mut()
        .resource_mut::<bevy_ecs::message::Messages<ModReport>>()
        .drain()
        .collect()
}

/// A `ChildOf` naming a parent that's gone, or the entity itself, does what
/// Bevy does: the relationship is removed (with Bevy's warning), the child
/// stays, and the game and the mod keep running.
#[test]
fn child_of_a_despawned_parent_or_itself_is_removed() {
    let mut app = game();
    let loaded_reports = load(
        &mut app,
        "use bevy::prelude::*;\n\
         fn setup(mut commands: Commands) {\n\
             let gone = commands.spawn(Node::default()).id();\n\
             commands.entity(gone).despawn();\n\
             commands.spawn((Text::new(\"orphan\"), ChildOf(gone)));\n\
             let me = commands.spawn(Text::new(\"self\")).id();\n\
             commands.entity(me).insert(ChildOf(me));\n\
         }\n\
         fn tick(texts: Query<&Text>) { let mut n = 0; for _ in &texts { n += 1; } info!(\"texts {}\", n); }\n\
         pub fn plugin(app: &mut App) { app.add_systems(Startup, setup).add_systems(Update, tick); }\n",
    );
    assert!(loaded(&loaded_reports), "{loaded_reports:?}");
    app.update();
    app.update();
    assert!(logs(&mut app).iter().any(|l| l == "texts 2"));
    let failed = reports(&mut app);
    assert!(failed.is_empty(), "{failed:?}");
    let world = app.world_mut();
    let mut q = world.query::<(&Text, Option<&ChildOf>)>();
    let mut seen: Vec<(String, bool)> = q
        .iter(world)
        .map(|(t, c)| (t.0.clone(), c.is_some()))
        .collect();
    seen.sort();
    assert_eq!(
        seen,
        [("orphan".to_owned(), false), ("self".to_owned(), false)]
    );
    assert_eq!(world.query::<&Children>().iter(world).count(), 0);
}

/// The mod that puts two of the game's nodes under each other: one
/// `ChildOf` each, in one call.
const CYCLE: &str = "use bevy::prelude::*;\n\
     fn tangle(nodes: Query<Entity, With<Node>>, mut commands: Commands) {\n\
         let mut all = Vec::new();\n\
         for e in &nodes { all.push(e); }\n\
         info!(\"tangle {}\", all.len());\n\
         if all.len() == 2 {\n\
             commands.spawn(Text::new(\"before\"));\n\
             commands.entity(all[0]).insert(ChildOf(all[1]));\n\
             commands.entity(all[1]).insert(ChildOf(all[0]));\n\
         }\n\
     }\n\
     pub fn plugin(app: &mut App) { app.add_systems(Update, tangle); }\n";

/// A `ChildOf` that would make an entity its own ancestor (A under B, B
/// under A) is refused: the call fails with a mod error and changes
/// nothing, and the game keeps running.
#[test]
fn a_child_of_cycle_is_refused() {
    let mut app = game();
    let a = app.world_mut().spawn(Node::default()).id();
    let b = app.world_mut().spawn(Node::default()).id();
    let loaded_reports = load(&mut app, CYCLE);
    assert!(loaded(&loaded_reports), "{loaded_reports:?}");
    // (The first frame ran it: its report came with the load's.)
    let mut failed = loaded_reports;
    let mut seen = logs(&mut app);
    for _ in 0..3 {
        app.update();
        failed.extend(reports(&mut app));
        seen.extend(logs(&mut app));
    }
    // It ran once and failed: what it logged isn't kept, as its commands
    // aren't, and it doesn't run again.
    assert!(seen.is_empty(), "{seen:?}");
    let failed = format!("{failed:?}");
    assert!(
        failed.contains("would make entity") && failed.contains("its own ancestor"),
        "{failed}"
    );
    let world = app.world_mut();
    assert!(world.get::<ChildOf>(a).is_none() && world.get::<ChildOf>(b).is_none());
    assert_eq!(world.query::<&Text>().iter(world).count(), 0);
}

/// The cycle through the world: B is already under A (the game put it
/// there), and the mod puts A under B.
#[test]
fn a_child_of_cycle_through_the_world_is_refused() {
    let mut app = game();
    let a = app.world_mut().spawn(Text::new("root")).id();
    let c = app.world_mut().spawn((Node::default(), ChildOf(a))).id();
    let b = app.world_mut().spawn((Text::new("leaf"), ChildOf(c))).id();
    let loaded_reports = load(
        &mut app,
        "use bevy::prelude::*;\n\
         fn tangle(texts: Query<(Entity, &Text)>, mut commands: Commands) {\n\
             for (root, r) in &texts { for (leaf, l) in &texts {\n\
                 if r.as_str() == \"root\" && l.as_str() == \"leaf\" { commands.entity(root).insert(ChildOf(leaf)); }\n\
             } }\n\
         }\n\
         pub fn plugin(app: &mut App) { app.add_systems(Update, tangle); }\n",
    );
    assert!(loaded(&loaded_reports), "{loaded_reports:?}");
    let mut failed = loaded_reports;
    for _ in 0..2 {
        app.update();
        failed.extend(reports(&mut app));
    }
    let failed = format!("{failed:?}");
    assert!(failed.contains("its own ancestor"), "{failed}");
    let world = app.world_mut();
    assert!(world.get::<ChildOf>(a).is_none());
    assert_eq!(world.get::<ChildOf>(b).map(|c| c.parent()), Some(c));
}

/// A game's grid survives a mod changing another field of the node
/// through `&mut Node`.
#[test]
fn a_games_grid_fields_survive_a_mods_write() {
    use bevy_ui::{Display, GridPlacement, GridTrack, RepeatedGridTrack};
    let mut app = game();
    let grid = Node {
        display: Display::Grid,
        width: Val::Px(10.0),
        grid_template_columns: vec![RepeatedGridTrack::flex(3, 1.0)],
        grid_template_rows: vec![RepeatedGridTrack::px(2, 20.0)],
        grid_auto_columns: vec![GridTrack::min_content()],
        grid_row: GridPlacement::span(2),
        grid_column: GridPlacement::start(2),
        ..Default::default()
    };
    let e = app.world_mut().spawn(grid.clone()).id();
    let reports = load(
        &mut app,
        "use bevy::prelude::*;\n\
         fn grow(mut nodes: Query<&mut Node>) {\n\
             for mut node in &mut nodes { if let Val::Px(w) = node.width { node.width = Val::Px(w + 5.0); } }\n\
         }\n\
         pub fn plugin(app: &mut App) { app.add_systems(Update, grow); }\n",
    );
    assert!(loaded(&reports), "{reports:?}");
    app.update();
    let node = app.world().get::<Node>(e).expect("the node").clone();
    let Val::Px(w) = node.width else {
        panic!("{:?}", node.width)
    };
    assert!(w > 10.0, "{w}");
    assert_eq!(
        node,
        Node {
            width: node.width,
            ..grid
        }
    );
}

/// A mod inserting a whole `Node` with `..default()` sets its grid fields
/// to Bevy's defaults, as Bevy's `Node::default()` does.
#[test]
fn a_mods_whole_node_resets_the_grid_fields() {
    use bevy_ui::{Display, GridPlacement};
    let mut app = game();
    let e = app
        .world_mut()
        .spawn(Node {
            display: Display::Grid,
            grid_row: GridPlacement::span(2),
            ..Default::default()
        })
        .id();
    let reports = load(
        &mut app,
        "use bevy::prelude::*;\n\
         fn reset(nodes: Query<Entity, With<Node>>, mut commands: Commands) {\n\
             for e in &nodes { commands.entity(e).insert(Node { width: px(1), ..default() }); }\n\
         }\n\
         pub fn plugin(app: &mut App) { app.add_systems(Update, reset); }\n",
    );
    assert!(loaded(&reports), "{reports:?}");
    app.update();
    let node = app.world().get::<Node>(e).expect("the node");
    assert_eq!(
        *node,
        Node {
            width: Val::Px(1.0),
            ..Default::default()
        }
    );
}

/// A panel with a button: the mod hears its presses (Bevy's `Activate`,
/// what `bevy_ui_widgets`' button triggers when clicked) through an
/// observer of the button and one of every press, and finds the pressed
/// node by its entity with `Query::get`.
const BUTTONS: &str = r#"
use bevy::prelude::*;
use bevy::ui_widgets::{Activate, Button};

#[derive(Component)]
struct Count;

fn setup(mut commands: Commands) {
    let panel = commands.spawn(Node::default()).id();
    commands
        .spawn((Button, Node { width: px(80), ..default() }, ChildOf(panel)))
        .observe(on_press);
    commands.spawn((Count, Text::new("0"), ChildOf(panel)));
}

fn on_press(
    press: On<Activate>,
    buttons: Query<(&Node, &ChildOf), With<Button>>,
    mut counts: Query<&mut Text, With<Count>>,
) {
    let Ok((node, child_of)) = buttons.get(press.entity) else {
        return;
    };
    for mut text in &mut counts {
        let n: u32 = text.parse().unwrap_or(0);
        **text = format!("{}", n + 1);
    }
    info!("pressed {:?} {}", node.width, child_of.parent() == press.entity);
}

fn heard(press: On<Activate>, buttons: Query<&Node, With<Button>>, mut nodes: Query<(Entity, &mut Node), Without<Button>>) {
    info!("heard {}", buttons.get(press.entity).is_ok());
    if let Ok((e, mut node)) = nodes.get_mut(press.entity) {
        node.height = px(5);
        info!("not a button {}", e == press.entity);
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, setup).add_observer(heard);
}
"#;

/// [`BUTTONS`]: two presses of the button and one of a plain node, as
/// Bevy's button triggers them.
#[test]
#[cfg(feature = "ui")]
fn a_mod_hears_its_buttons() {
    use bevy_ui_widgets::{Activate, Button};
    let mut app = game();
    let reports = load(&mut app, BUTTONS);
    assert!(loaded(&reports), "{reports:?}");
    app.update();
    logs(&mut app);
    let world = app.world_mut();
    let button = world
        .query_filtered::<Entity, With<Button>>()
        .single(world)
        .expect("one button");
    let plain = world.spawn(Node::default()).id();
    world.trigger(Activate { entity: button });
    world.trigger(Activate { entity: button });
    world.trigger(Activate { entity: plain });
    world.flush();
    app.update();
    // As Bevy runs them (the `panel` example shows it, run as Rust too):
    // the global observer, then the button's own.
    assert_eq!(
        logs(&mut app),
        [
            "heard true",
            "pressed Px(80.0) false",
            "heard true",
            "pressed Px(80.0) false",
            "heard false",
            "not a button true",
        ]
    );
    let world = app.world_mut();
    let mut texts = world.query::<&Text>();
    assert_eq!(texts.single(world).expect("the count").0, "2");
    assert_eq!(
        world.get::<Node>(plain).expect("the node").height,
        Val::Px(5.0)
    );
}

/// Without the `ui` feature mods aren't given `Button` or `Activate` (the
/// plugin doesn't register them, and only what's registered is declared):
/// importing them is rustc's E0432, as with a Bevy built without
/// `bevy_ui_widgets`. (Run with `--no-default-features --features
/// compiler`.)
#[test]
#[cfg(not(feature = "ui"))]
fn without_ui_mods_have_no_buttons() {
    let mut app = game();
    let seen = format!("{:?}", load(&mut app, BUTTONS));
    assert!(
        seen.contains("unresolved import `bevy::ui_widgets::Activate`")
            && seen.contains("unresolved import `bevy::ui_widgets::Button`"),
        "{seen}"
    );
}

/// `query.get(entity)?` in a system that returns Bevy's `Result`: an entity
/// the query doesn't match is Bevy's `QueryEntityError`, which reads as
/// Bevy's does, and the system's `Err` is reported. A query with `Entity`
/// in it finds the row by that item.
#[test]
fn query_get_gives_bevys_error() {
    let mut app = game();
    let plain = app.world_mut().spawn(Node::default()).id();
    let text = app.world_mut().spawn(Text::new("t")).id();
    let reports = load(
        &mut app,
        "use bevy::prelude::*;\n\
         fn look(texts: Query<(&Text, Entity)>, nodes: Query<Entity, (With<Node>, Without<Text>)>) -> Result {\n\
             for e in &nodes {\n\
                 info!(\"{}\", texts.get(e).unwrap_err());\n\
                 info!(\"{:?}\", texts.get(e).is_err());\n\
             }\n\
             for (t, e) in &texts {\n\
                 let (again, same) = texts.get(e)?;\n\
                 info!(\"{} {}\", again.as_str(), same == e && t.as_str() == again.as_str());\n\
                 (nodes).get(e)?;\n\
             }\n\
             Ok(())\n\
         }\n\
         pub fn plugin(app: &mut App) { app.add_systems(Update, look); }\n",
    );
    assert!(loaded(&reports), "{reports:?}");
    let mut seen = reports;
    app.update();
    seen.extend(self::reports(&mut app));
    let lines = logs(&mut app);
    // What Bevy's `QueryEntityError` prints for these entities.
    let world = app.world_mut();
    let mut q = world.query::<&Text>();
    let no_text = q.get(world, plain).unwrap_err().to_string();
    let mut q = world.query_filtered::<Entity, (With<Node>, Without<Text>)>();
    let no_node = q.get(world, text).unwrap_err().to_string();
    assert_eq!(lines, [no_text, "true".to_owned(), "t true".to_owned()]);
    let seen = format!("{seen:?}");
    assert!(seen.contains(&no_node), "{seen}");
}

/// `query.get` takes an `Entity`, as rustc says: anything else is a type
/// error (E0308) and the mod doesn't load.
#[test]
fn query_get_takes_an_entity() {
    let mut app = game();
    let reports = load(
        &mut app,
        "use bevy::prelude::*;\n\
         fn look(texts: Query<&Text>) { let _ = texts.get(3u32); }\n\
         pub fn plugin(app: &mut App) { app.add_systems(Update, look); }\n",
    );
    let seen = format!("{reports:?}");
    assert!(
        seen.contains("E0308") && seen.contains("CompileFailed"),
        "{seen}"
    );
}

/// Loads a mod with the system `look(<body>`: whether it loaded with no
/// notes, and its reports as one string.
fn refused(body: &str) -> (bool, String) {
    let mut app = game();
    let source = format!(
        "use bevy::prelude::*;\n\
         const E: Entity = Entity::PLACEHOLDER;\n\
         fn look({body}\n\
         pub fn plugin(app: &mut App) {{ app.add_systems(Update, look); }}\n"
    );
    let reports = load(&mut app, &source);
    (loaded(&reports), format!("{reports:?}"))
}

/// `get_mut` borrows the query mutably, as rustc's `Query::get_mut(&mut
/// self)` does: the errors are rustc's (taken from a Bevy program
/// checked with cargo), and point at the query.
#[test]
fn get_mut_borrows_the_query() {
    // Each error's code, and where it points: at the query, as rustc's
    // does (Oxeon words the messages its own way, as for any variable).
    let cases = [
        (
            "q: Query<&mut Text>) { let _ = q.get_mut(E); }",
            "E0596",
            "panel.ox:3:40",
        ),
        (
            "mut q: Query<&mut Text>) { let a = q.get_mut(E).unwrap(); \
             let b = q.get_mut(E).unwrap(); info!(\"{} {}\", a.as_str(), b.as_str()); }",
            "E0499",
            "panel.ox:3:75",
        ),
        (
            "mut q: Query<&mut Text>) { for a in &mut q { \
             let b = q.get_mut(E).unwrap(); info!(\"{} {}\", a.as_str(), b.as_str()); } }",
            "E0499",
            "panel.ox:3:62",
        ),
        (
            "mut q: Query<&mut Text>) { let a = q.get_mut(E).unwrap(); \
             let b = q.get(E).unwrap(); info!(\"{} {}\", a.as_str(), b.as_str()); }",
            "E0502",
            "panel.ox:3:75",
        ),
    ];
    for (body, code, at) in cases {
        let (_, seen) = refused(body);
        assert!(
            seen.contains(&format!("{at}: error[{code}]: ")) && seen.contains("CompileFailed"),
            "{body}: {seen}"
        );
    }
}

/// What rustc accepts still loads: `get_mut` results used one after
/// another, `get` twice, and `get` inside `for _ in &q`.
#[test]
fn get_mut_borrows_end_where_rustc_ends_them() {
    for body in [
        "mut q: Query<&mut Text>) { if let Ok(mut a) = q.get_mut(E) { a.push('!'); } \
         if let Ok(b) = q.get_mut(E) { info!(\"{}\", b.as_str()); } }",
        "q: Query<&Text>) { let a = q.get(E); let b = q.get(E); \
         info!(\"{:?} {:?}\", a.map(|t| t.len()), b.map(|t| t.len())); }",
        "q: Query<&Text>) { for a in &q { let b = q.get(E); \
         info!(\"{} {}\", a.as_str(), b.is_ok()); } }",
        "mut q: Query<&mut Text>) { let n = q.get(E).map(|t| t.len()).unwrap_or(0); \
         if let Ok(mut t) = q.get_mut(E) { t.push_str(&n.to_string()); } }",
    ] {
        let (loaded, seen) = refused(body);
        assert!(loaded, "{body}: {seen}");
    }
}

/// A helper lent `&Query` can't take its items mutably, as rustc's
/// `get_mut(&mut self)` can't through a `&` (E0596, at the query); one
/// lent `&mut Query` can, and so can its own helpers.
#[test]
fn get_mut_through_a_lent_query_is_rustcs() {
    let (ok, seen) = refused(
        "mut q: Query<&mut Text>) { helper(&q); }\n\
         fn helper(q: &Query<&mut Text>) { let _ = q.get_mut(E); }",
    );
    assert!(
        !ok && seen.contains("panel.ox:4:43: error[E0596]: "),
        "{seen}"
    );
    let (ok, seen) = refused(
        "mut q: Query<&mut Text>) { helper(&mut q); }\n\
         fn helper(q: &mut Query<&mut Text>) { if let Ok(mut t) = q.get_mut(E) { t.push('!'); } \
         more(q); more(&*q); }\n\
         fn more(q: &Query<&mut Text>) { for t in q.iter() { info!(\"{}\", t.as_str()); } }",
    );
    assert!(ok, "{seen}");
}

/// `tests/mods/lent.ox`, compiled by rustc: the native side of
/// [`queries_lent_to_closures_and_pointers_match_bevys`].
#[path = "mods/lent.ox"]
mod lent_mod;

/// Queries captured by closures (`Fn` with `get`, `FnMut` with
/// `get_mut`), lent through a function pointer, a `&dyn Fn` and a
/// `Box<dyn Fn>`: the texts a mod writes are those the same code
/// compiled by rustc writes.
#[test]
fn queries_lent_to_closures_and_pointers_match_bevys() {
    let run = |native: bool| {
        let mut app = game_with(|app| {
            if native {
                app.add_plugins(lent_mod::plugin);
            }
        });
        if native {
            app.update();
        } else {
            let reports = load(&mut app, include_str!("mods/lent.ox"));
            assert!(loaded(&reports), "{reports:?}");
        }
        app.update();
        tree(app.world_mut())
    };
    let native = run(true);
    assert_eq!(
        native,
        "sum 7 count 3 boxed 70 summed 8 doubled 21 kids 3 atrue bb!true c7true[a bb! c7]\n"
    );
    assert_eq!(run(false), native);
}

/// A closure capturing a query borrows it as rustc's does: shared by
/// `|..| q.get(..)` (E0502 with a `get_mut` while it lives), exclusively
/// by `|..| q.get_mut(..)` (E0499 with another `get_mut`, E0502 with a
/// `get`); a closure lent `&Query` can't `get_mut` through it (E0596).
#[test]
fn closures_borrow_queries_as_rustcs_do() {
    for (body, code) in [
        (
            "mut q: Query<&mut Text>) { let f = |e: Entity| q.get(e).is_ok(); \
             let _ = q.get_mut(E); info!(\"{}\", f(E)); }",
            "E0502",
        ),
        (
            "mut q: Query<&mut Text>) { let mut f = |e: Entity| { let _ = q.get_mut(e); }; \
             let _ = q.get_mut(E); f(E); }",
            "E0499",
        ),
        (
            "mut q: Query<&mut Text>) { let mut f = |e: Entity| { let _ = q.get_mut(e); }; \
             let _ = q.get(E); f(E); }",
            "E0502",
        ),
        (
            "mut q: Query<&mut Text>) { let f = |q: &Query<&mut Text>| { let _ = q.get_mut(E); }; \
             f(&q); }",
            "E0596",
        ),
        // A lent `&mut Query` returned: two calls' results alias the query.
        (
            "mut q: Query<&mut Text>) { \
             fn first_mut<'a, 'w, 's, 'x>(q: &'a mut Query<'w, 's, &'x mut Text>) \
             -> &'a mut Query<'w, 's, &'x mut Text> { q } \
             let x = first_mut(&mut q); let y = first_mut(&mut q); \
             let _ = x.get_mut(E); let _ = y.get_mut(E); }",
            "E0499",
        ),
    ] {
        let (ok, seen) = refused(body);
        assert!(
            !ok && seen.contains(&format!("error[{code}]: ")) && seen.contains("CompileFailed"),
            "{body}: {seen}"
        );
    }
}

/// `tests/mods/moved.ox`, compiled by rustc: the native side of
/// [`queries_moved_into_closures_match_bevys`].
#[path = "mods/moved.ox"]
mod moved_mod;

/// A system's own queries moved into `move` closures (`get_mut` through
/// the closure's `mut` copy, `iter`, lent on to a helper, moved on into
/// an inner closure): the texts a mod writes are those the same code
/// compiled by rustc writes.
#[test]
fn queries_moved_into_closures_match_bevys() {
    let run = |native: bool| {
        let mut app = game_with(|app| {
            if native {
                app.add_plugins(moved_mod::plugin);
            }
        });
        if native {
            app.update();
        } else {
            let reports = load(&mut app, include_str!("mods/moved.ox"));
            assert!(loaded(&reports), "{reports:?}");
        }
        app.update();
        tree(app.world_mut())
    };
    let native = run(true);
    assert_eq!(native, "count 3 summed 14 kids 4[a bb! c]\n");
    assert_eq!(run(false), native);
}

/// `tests/mods/picked.ox`, compiled by rustc: the native side of
/// [`lent_queries_returned_and_reassigned_match_bevys`].
#[path = "mods/picked.ox"]
mod picked_mod;

/// Lent queries returned from functions (`&Query`, `&mut Query`,
/// `Option<&Query>` unwrapped), a lent query's variable assigned again,
/// and a helper returning a closure that captures one: the texts a mod
/// writes are those the same code compiled by rustc writes.
#[test]
fn lent_queries_returned_and_reassigned_match_bevys() {
    let run = |native: bool| {
        let mut app = game_with(|app| {
            if native {
                app.add_plugins(picked_mod::plugin);
            }
        });
        if native {
            app.update();
        } else {
            let reports = load(&mut app, include_str!("mods/picked.ox"));
            assert!(loaded(&reports), "{reports:?}");
        }
        app.update();
        tree(app.world_mut())
    };
    let native = run(true);
    assert_eq!(
        native,
        "picked 14 unwrapped 7 missing true walked 28 summer 8 let 7[a bb!! c]\n"
    );
    assert_eq!(run(false), native);
}

/// `tests/mods/copied.ox`, compiled by rustc: the native side of
/// [`read_only_queries_are_copies_as_in_bevy`].
#[path = "mods/copied.ox"]
mod copied_mod;

/// A read-only query is `Copy` in Bevy: used after it's moved into a
/// closure, moved into two, in a tuple moved twice, and a closure holding
/// one copied and cloned, the texts a mod writes are rustc's.
#[test]
fn read_only_queries_are_copies_as_in_bevy() {
    let run = |native: bool| {
        let mut app = game_with(|app| {
            if native {
                app.add_plugins(copied_mod::plugin);
            }
        });
        if native {
            app.update();
        } else {
            let reports = load(&mut app, include_str!("mods/copied.ox"));
            assert!(loaded(&reports), "{reports:?}");
        }
        app.update();
        tree(app.world_mut())
    };
    let native = run(true);
    assert_eq!(
        native,
        "sum 7 7 7 twice 4 after 2 pair 12 22 outer 5 5[a bb c]\n"
    );
    assert_eq!(run(false), native);
}

/// A `MessageReader` isn't `Copy` in Bevy (copies would share its
/// cursor), and neither is a query with an item not known to be read-only
/// (`&mut` nested in a tuple or an `Option`): moved twice, used after a
/// move, or a closure holding one copied, is rustc's E0382.
#[test]
fn readers_and_nested_writing_items_move() {
    for body in [
        "mut r: MessageReader<Hit>) { let mut f = move || { let mut n = 0; \
         for _ in r.read() { n += 1; } n }; let mut g = move || { let mut n = 0; \
         for _ in r.read() { n += 1; } n }; info!(\"{} {}\", f(), g()); }\n\
         #[derive(Message)] struct Hit;",
        "mut r: MessageReader<Hit>) { let mut f = move || { let mut n = 0; \
         for _ in r.read() { n += 1; } n }; let mut g = f; \
         info!(\"{} {}\", f(), g()); }\n#[derive(Message)] struct Hit;",
        "q: Query<(Entity, (&mut Text, &Node))>) { let f = move || q.iter().len(); \
         info!(\"{} {}\", f(), q.iter().len()); }",
        "q: Query<Option<&mut Text>>) { let f = move || q.iter().len(); \
         info!(\"{} {}\", f(), q.iter().len()); }",
    ] {
        let (ok, seen) = refused(body);
        assert!(!ok && seen.contains("error[E0382]: "), "{body}: {seen}");
    }
}

/// A writing query used after it's moved into a closure is rustc's E0382.
#[test]
fn a_query_used_after_its_move_is_e0382() {
    let (ok, seen) = refused(
        "mut q: Query<&mut Text>) { let mut f = move |e: Entity| q.get_mut(e).is_ok(); \
         info!(\"{} {}\", f(E), q.get(E).is_ok()); }",
    );
    assert!(!ok && seen.contains("error[E0382]: "), "{seen}");
}

/// A closure holding a writing query by value isn't `Copy` or `Clone`
/// (rustc's E0382 and E0277): two copies would both write the same rows.
#[test]
fn a_closure_holding_a_query_is_neither_copy_nor_clone() {
    for (body, code) in [
        (
            "mut q: Query<&mut Text>) { let mut f = move |e: Entity| q.get_mut(e).is_ok(); \
             let mut g = f; info!(\"{} {}\", f(E), g(E)); }",
            "error[E0382]: ",
        ),
        (
            "mut q: Query<&mut Text>) { let mut f = move |e: Entity| q.get_mut(e).is_ok(); \
             let mut g = f.clone(); info!(\"{} {}\", f(E), g(E)); }",
            "error[E0277]: ",
        ),
    ] {
        let (ok, seen) = refused(body);
        assert!(!ok && seen.contains(code), "{body}: {seen}");
    }
}

/// A writing query a move closure holds, moved again into two inner ones,
/// is E0382 (rustc's), as is one in a tuple moved twice.
#[test]
fn a_held_query_moved_twice_is_e0382() {
    for body in [
        "mut q: Query<&mut Text>) { let mut f = move || { let mut a = move |e: Entity| \
         q.get_mut(e).is_ok(); let mut b = move |e: Entity| q.get_mut(e).is_ok(); \
         a(E) && b(E) }; info!(\"{}\", f()); }",
        "mut q: Query<&mut Text>) { let mut t = (q, 1); let mut a = move |e: Entity| \
         t.0.get_mut(e).is_ok(); let mut b = move |e: Entity| t.0.get_mut(e).is_ok(); \
         info!(\"{} {}\", a(E), b(E)); }",
    ] {
        let (ok, seen) = refused(body);
        assert!(!ok && seen.contains("error[E0382]: "), "{body}: {seen}");
    }
    // Moved on once, as rustc lets it.
    let (ok, seen) = refused(
        "mut q: Query<&mut Text>) { let mut f = move || { let mut a = move |e: Entity| \
         q.get_mut(e).is_ok(); a(E) }; info!(\"{}\", f()); }",
    );
    assert!(ok, "{seen}");
}

/// A `move` closure that moves its held query on into an inner closure is
/// `FnOnce`, as rustc makes it: calling it twice is E0382 (two inner
/// closures would both write the rows), and passing it where `Fn` is
/// required is E0525. Called once, it runs.
#[test]
fn a_closure_moving_its_query_on_is_fn_once() {
    let inner = "move || move |e: Entity| { let Ok(mut x) = t.get_mut(e) else { return; }; \
                 x.0.push('!'); }";
    for (body, code) in [
        (
            format!(
                "mut t: Query<&mut Text>) {{ let outer = {inner}; let mut a = outer(); let mut b = outer(); a(E); b(E); }}"
            ),
            "error[E0382]: ",
        ),
        (
            format!(
                "mut t: Query<&mut Text>) {{ let outer = {inner}; call(outer); }}\n\
                 fn call<F: Fn() -> G, G: FnMut(Entity)>(f: F) {{ let mut g = f(); g(E); }}"
            ),
            "error[E0525]: ",
        ),
    ] {
        let (ok, seen) = refused(&body);
        assert!(!ok && seen.contains(code), "{body}: {seen}");
    }
    let mut app = game();
    let e = app.world_mut().spawn(Text::new("t")).id();
    let reports = load(
        &mut app,
        "use bevy::prelude::*;\n\
         fn look(mut t: Query<&mut Text>, all: Query<Entity, With<Text>>) {\n\
             let mut ids = Vec::new();\n\
             for e in &all { ids.push(e); }\n\
             let outer = move || move |e: Entity| {\n\
                 let Ok(mut x) = t.get_mut(e) else { return; };\n\
                 x.0.push('!');\n\
             };\n\
             let mut a = outer();\n\
             for e in ids { a(e); a(e); }\n\
         }\n\
         pub fn plugin(app: &mut App) { app.add_systems(Update, look); }\n",
    );
    assert!(loaded(&reports), "{reports:?}");
    // Each frame, the inner closure writes the row twice.
    let before = app.world().get::<Text>(e).unwrap().0.clone();
    app.update();
    assert_eq!(app.world().get::<Text>(e).unwrap().0, format!("{before}!!"));
}

/// A query moved into a closure the host keeps (one observing an entity)
/// is refused with a note naming it: the query's rows are the system
/// call's, gone when the observer runs. (rustc refuses it too: the
/// closure must be `'static`.)
#[test]
fn a_query_moved_into_a_kept_closure_is_refused() {
    let (ok, seen) = refused(
        "q: Query<&Text>, mut commands: Commands) { commands.spawn(Text::new(\"x\"))\
         .observe(move |_a: On<Activate>| { info!(\"{}\", q.get(E).is_ok()); }); }",
    );
    assert!(
        !ok && seen
            .contains("a closure observes an entity but won't run: it captures `q`, a `Query<"),
        "{seen}"
    );
}

/// A function returning a lent query (`-> &Query`, `Option<&Query>`, a
/// generic `T` that is one, as `Option::unwrap`'s), and a lent query's
/// variable assigned again (`cur = b`, an `if`'s arms, a lent parameter):
/// compiled, every system with them.
#[test]
fn lent_queries_returned_or_assigned_again_compile() {
    let sum = "\nfn sum(q: &Query<&Text>) -> usize { let mut n = 0; for _ in q { n += 1; } n }";
    for body in [
        "q: Query<&Text>) { let p = pick(&q); let k = move || sum(p); info!(\"{}\", k()); }\n\
         fn pick<'a>(q: &'a Query<&'a Text>) -> &'a Query<&'a Text> { q }",
        "q: Query<&Text>) { if let Some(p) = some(&q) { info!(\"{}\", sum(p)); } }\n\
         fn some<'a>(q: &'a Query<&'a Text>) -> Option<&'a Query<&'a Text>> { Some(q) }",
        "q: Query<&Text>) { let o = Some(&q); info!(\"{}\", sum(o.unwrap())); }",
        "q: Query<&Text>, r: Query<&Text>) { info!(\"{}\", two(&q, &r)); }\n\
         fn two(a: &Query<&Text>, b: &Query<&Text>) -> usize { let mut cur = a; cur = b; sum(cur) }",
        "q: Query<&Text>, r: Query<&Text>) { info!(\"{}\", two(&q, Some(&r))); }\n\
         fn two(a: &Query<&Text>, o: Option<&Query<&Text>>) -> usize { \
         let mut cur = a; if let Some(b) = o { cur = b; } sum(cur) }",
        "q: Query<&Text>, r: Query<&Text>) { info!(\"{}\", two(&q, &r, E == E)); }\n\
         fn two(a: &Query<&Text>, b: &Query<&Text>, f: bool) -> usize { \
         let cur = if f { a } else { b }; sum(cur) }",
        "q: Query<&Text>, r: Query<&Text>) { info!(\"{}\", two(&q, &r)); }\n\
         fn two(mut a: &Query<&Text>, b: &Query<&Text>) -> usize { let c = a; a = b; sum(a) + sum(c) }",
    ] {
        let body = format!("{body}{sum}");
        let (ok, seen) = refused(&body);
        assert!(ok && !seen.contains("isn't compiled"), "{body}: {seen}");
    }
}

/// A closure a helper returns, capturing a lent query, can't reach where
/// the host would keep it (observing an entity): the query's rows are
/// the system call's. rustc's E0597, as the observer must be `'static`.
#[test]
fn a_returned_closure_capturing_a_lent_query_is_not_kept() {
    let (ok, seen) = refused(
        "q: Query<&Text>, mut commands: Commands) { let f = counter(&q); \
         commands.spawn(Text::new(\"x\")).observe(move |_a: On<Activate>| { info!(\"{}\", f()); }); }\n\
         fn counter<'a>(q: &'a Query<&'a Text>) -> impl Fn() -> bool + 'a { move || q.get(E).is_ok() }",
    );
    assert!(
        !ok && seen.contains("error[E0597]: `q` does not live long enough"),
        "{seen}"
    );
}

/// A lent query's type is the system query's, filters and the items'
/// order included: where they differ it's rustc's E0308, with rustc's
/// message (from a Bevy program checked with cargo), at the `&q`.
#[test]
fn a_lent_query_has_its_system_query_s_type() {
    let label = "\n#[derive(Component)] struct Label;";
    for (body, at, expected, found) in [
        (
            format!(
                "q: Query<&Text, Without<Label>>) {{ helper(&q); }}\n\
                 fn helper(q: &Query<&Text>) {{ let _ = q.get(E); }}{label}"
            ),
            "3:51",
            "&Query<'_, '_, &Text>",
            "&Query<'_, '_, &Text, Without<Label>>",
        ),
        (
            "q: Query<(Entity, &Text)>) { helper(&q); }\n\
             fn helper(q: &Query<(&Text, Entity)>) { let _ = q.get(E); }"
                .to_owned(),
            "3:45",
            "&Query<'_, '_, (&Text, Entity)>",
            "&Query<'_, '_, (Entity, &Text)>",
        ),
        (
            "q: Query<&Text, Added<Text>>) { helper(&q); }\n\
             fn helper(q: &Query<&Text, Changed<Text>>) { let _ = q.get(E); }"
                .to_owned(),
            "3:48",
            "&Query<'_, '_, &Text, Changed<Text>>",
            "&Query<'_, '_, &Text, Added<Text>>",
        ),
        (
            format!(
                "q: Query<&Text, (With<Node>, Without<Label>)>) {{ helper(&q); }}\n\
                 fn helper(q: &Query<&Text, (Without<Label>, With<Node>)>) {{ let _ = q.get(E); }}\
                 {label}"
            ),
            "3:65",
            "&Query<'_, '_, &Text, (Without<Label>, With<Node>)>",
            "&Query<'_, '_, &Text, (With<Node>, Without<Label>)>",
        ),
    ] {
        let (ok, seen) = refused(&body);
        let error = format!(
            "panel.ox:{at}: error[E0308]: mismatched types: expected `{expected}`, found `{found}`"
        );
        assert!(!ok && seen.contains(&error), "{body}: {seen}");
    }
}

/// A reference into a lent query's rows can't outlive the system: kept
/// in a resource it's rustc's E0597 at the `&q`. (A `Local` holding a
/// reference isn't kept: the system is refused with a note.)
#[test]
fn a_lent_query_s_rows_stay_in_the_system() {
    let first = "\nfn first<'a>(q: &'a Query<&Text>) -> Option<&'a Text> { for t in q { return Some(t); } None }";
    let keep = "\n#[derive(Resource)] struct Keep(Option<&'static Text>);";
    let (ok, seen) = refused(&format!(
        "q: Query<&Text>, mut keep: ResMut<Keep>) {{ keep.0 = first(&q); }}{first}{keep}"
    ));
    assert!(
        !ok && seen.contains(
            // (`seen` is `Debug`'s: the line break is `\n`.)
            "panel.ox:3:67: error[E0597]: `q` does not live long enough\\n  \
             panel.ox:3:52: assignment requires that `q` is borrowed for `'static`"
        ),
        "{seen}"
    );
    let (ok, seen) = refused(&format!(
        "q: Query<&Text>, mut keep: ResMut<Keep>) {{ *keep = Keep(first(&q)); }}{first}{keep}"
    ));
    assert!(
        !ok && seen.contains("error[E0597]: `q` does not live long enough"),
        "{seen}"
    );
    let (ok, seen) = refused(&format!(
        "q: Query<&Text>, mut keep: Local<Option<&'static Text>>) {{ *keep = first(&q); }}{first}"
    ));
    assert!(
        !ok && seen.contains("error[E0597]: `q` does not live long enough"),
        "{seen}"
    );
    let (ok, seen) =
        refused("q: Query<&Text>, mut keep: Local<Option<&'static Text>>) { *keep = None; }");
    assert!(
        !ok && seen.contains("Loaded")
            && seen.contains(
                "`look` isn't compiled to WebAssembly yet: it takes `Local<Option<&Text>>`: a `Local` holds"
            ),
        "{seen}"
    );
}

/// A system spawns components made from its own values (a clone, a
/// `format!`), and passes an entity from a borrowed query's rows beside
/// a `&mut` query: nothing of its own is stored where it outlives it.
#[test]
fn values_made_from_locals_are_spawned() {
    let (ok, seen) = refused(
        "mut commands: Commands, q: Query<(Entity, &Tag)>, mut t: Query<&mut Text>) { \
         let local = String::from(\"a\"); commands.spawn(Tag::new(local.clone())); \
         commands.spawn(Tag::new(format!(\"{}-{}\", local, 1))); \
         for (e, _) in &q { touch(&mut t, e); } }\n\
         #[derive(Component)] struct Tag(String);\n\
         impl Tag { fn new(s: String) -> Tag { Tag(s) } }\n\
         fn touch(t: &mut Query<&mut Text>, e: Entity) { if let Ok(mut x) = t.get_mut(e) { x.0.push('!'); } }\n",
    );
    assert!(ok, "{seen}");
}

/// `Option<&T>` items aren't compiled in a mod's queries yet: a system
/// and a helper querying one are told so, and the rest of the mod loads.
#[test]
fn optional_items_are_not_lent_yet() {
    let (ok, seen) = refused(
        "q: Query<(&Text, Option<&Label>)>) { info!(\"{}\", helper(&q)); }\n\
         fn helper(q: &Query<(&Text, Option<&Label>)>) -> usize { \
         let mut n = 0; for (_, l) in q { if l.is_some() { n += 1; } } n }\n\
         #[derive(Component)] struct Label;",
    );
    assert!(
        !ok && seen.contains("Loaded")
            && seen.contains("`look` isn't compiled to WebAssembly yet: it queries `Option`")
            && seen.contains(
                "`helper` isn't compiled to WebAssembly yet: it queries `Option<&Label>`"
            ),
        "{seen}"
    );
}

/// `tests/mods/helpers.ox`, compiled by rustc: the native side of
/// [`helpers_match_bevys`].
#[path = "mods/helpers.ox"]
mod helpers_mod;

/// Systems lending their queries to helpers (`&Query`, `&mut Query`),
/// which call `get`/`get_mut`, iterate them, pass them on (`&mut` twice in
/// a row), return references into them, and are shared by two systems;
/// queries with `Added`/`Changed` filters lent too: the texts a mod writes are those the same code
/// compiled by rustc writes.
#[test]
fn helpers_match_bevys() {
    let run = |native: bool| {
        let mut app = game_with(|app| {
            if native {
                app.add_plugins(helpers_mod::plugin);
            }
        });
        // The frame `load` ends with runs the mod's systems once: the game
        // gets one too (`tally` keeps a line per frame).
        if native {
            app.update();
        } else {
            let reports = load(&mut app, include_str!("mods/helpers.ox"));
            assert!(loaded(&reports), "{reports:?}");
        }
        app.update();
        app.update();
        tree(app.world_mut())
    };
    let native = run(true);
    assert_eq!(
        native,
        "sum 14 a=6 bb!=8 c=0 longest bb![a bb! c]\n\
         tally |sum 14 added 2 changed 2;.. |sum 14 added 0 changed 0;.. \
         |sum 14 added 0 changed 0;..\n"
    );
    assert_eq!(run(false), native);
}

/// `tests/mods/tree.ox`, compiled by rustc: the native side of
/// [`children_match_bevys`].
#[path = "mods/tree.ox"]
mod tree_mod;

/// The UI tree under each root (by its text, roots sorted): each node's
/// text, its `TextFont`'s size and weight when it has one, and its
/// children in `Children`'s order.
fn tree(world: &mut World) -> String {
    use bevy_text::TextFont;
    fn node(world: &World, e: Entity, out: &mut String) {
        let text = world.get::<Text>(e).map_or("-", |t| t.0.as_str());
        out.push_str(text);
        if let Some(font) = world.get::<TextFont>(e)
            && *font != TextFont::default()
        {
            out.push_str(&format!("({:?} {})", font.font_size, font.weight.0));
        }
        if let Some(children) = world.get::<Children>(e) {
            out.push('[');
            for (i, c) in children.iter().enumerate() {
                if i > 0 {
                    out.push(' ');
                }
                node(world, c, out);
            }
            out.push(']');
        }
    }
    let mut roots: Vec<Entity> = world
        .query_filtered::<Entity, (Without<ChildOf>, Or<(With<Text>, With<Children>)>)>()
        .iter(world)
        .collect();
    roots.sort_by_key(|&e| world.get::<Text>(e).map(|t| t.0.clone()));
    let mut out = String::new();
    for e in roots {
        node(world, e, &mut out);
        out.push('\n');
    }
    out
}

/// `tests/mods/filters.ox`, compiled by rustc: the native side of
/// [`filter_aliases_match_bevys`].
#[path = "mods/filters.ox"]
mod filters_mod;

/// Query filters and data written as type aliases (a tuple, an alias of
/// an alias, a generic alias) filter as written out: the mod's three
/// `&mut Text` queries stay apart, as Bevy keeps them for the same code
/// compiled by rustc, instead of conflicting (B0001) and panicking.
#[test]
fn filter_aliases_match_bevys() {
    let run = |native: bool| {
        let mut app = game_with(|app| {
            if native {
                app.add_plugins(filters_mod::plugin);
            }
        });
        // The frame `load` ends with runs the mod's systems once: the game
        // gets one too.
        if native {
            app.update();
        } else {
            let reports = load(&mut app, include_str!("mods/filters.ox"));
            assert!(loaded(&reports), "{reports:?}");
        }
        app.update();
        app.update();
        tree(app.world_mut())
    };
    let native = run(true);
    assert_eq!(native, "boss!!!\nguard+++\nminion...\nshielded boss!!!\n");
    assert_eq!(run(false), native);
}

/// Only Bevy's filters filter. A mod's own `struct With<T>`, `Or<..>`
/// (written out, through an alias, or an alias from another module) and
/// a filter written as a query's data aren't compiled, with a note,
/// rather than run unfiltered (two `&mut Text` queries would then
/// conflict, Bevy's B0001). The rest of the mod loads.
#[test]
fn filters_mods_cant_use_are_refused() {
    let mark = "\n#[derive(Component)] struct Mark;";
    let cases = [
        (
            format!("q: Query<&mut Text, With<Mark>>) {{}}{mark}\nstruct With<T>(T);"),
            "it filters its query by `With<Mark>`, which mods can't use yet",
        ),
        (
            format!("q: Query<&mut Text, Or<(With<Mark>, Without<Text>)>>) {{}}{mark}"),
            "it filters its query by `Or<(With<Mark>, Without<Text>)>`",
        ),
        (
            format!("q: Query<&mut Text, F>) {{}}{mark}\ntype F = (Or<(With<Mark>,)>,);"),
            "it filters its query by `Or<(With<Mark>,)>`",
        ),
        (
            format!(
                "q: Query<&mut Text, m::F>) {{}}{mark}\n\
                 mod m {{ use bevy::prelude::*; pub type F = Or<(With<super::Mark>, Changed<Text>)>; }}"
            ),
            "it filters its query by `Or<(With<Mark>, Changed<Text>)>`",
        ),
        (
            format!("q: Query<With<Mark>>) {{}}{mark}"),
            "it queries `With<Mark>`, a filter",
        ),
        (
            format!("q: Query<(&mut Text, Or<(With<Mark>,)>)>) {{}}{mark}"),
            "it queries `Or<(With<Mark>,)>`, a filter",
        ),
    ];
    for (body, note) in cases {
        let (ok, seen) = refused(&body);
        assert!(
            !ok && seen.contains("Loaded")
                && seen.contains(&format!("`look` isn't compiled to WebAssembly yet: {note}")),
            "{body}\n{seen}"
        );
    }
}

/// `with_children`, `with_child`, `children!` (nested, and inserted into
/// an entity that has children) and `TextFont`: the tree a mod builds is
/// the one Bevy builds from the same code compiled by rustc, children in
/// the same order, and a mod's writes to a `TextFont` and reads of
/// `Children` are Bevy's.
#[test]
fn children_match_bevys() {
    let run = |native: bool| {
        let mut app = game_with(|app| {
            app.register_type::<bevy_text::TextFont>();
            if native {
                app.add_plugins(tree_mod::plugin);
            }
        });
        if !native {
            let reports = load(&mut app, include_str!("mods/tree.ox"));
            assert!(loaded(&reports), "{reports:?}");
        }
        app.update();
        app.update();
        tree(app.world_mut())
    };
    let native = run(true);
    assert_eq!(
        native,
        "-[orphan's child]\n\
         list of 3, first one[one two(Px(14.0) 400) three[nested deeper[]]]\n\
         old\n\
         panel[title(Px(24.0) 400) row[a b(Px(17.0) 400)] tail(Px(10.0) 700) last]\n\
         swap[new]\n"
    );
    assert_eq!(run(false), native);
}

/// `Children`' entities are private, as in Bevy: a mod can't build one
/// with entities of its choosing (rustc's E0423), only read it.
#[test]
fn children_cant_be_built_with_entities() {
    let (ok, seen) = refused("mut commands: Commands) { commands.spawn(Children(vec![E])); }");
    assert!(!ok && seen.contains("E0423"), "{seen}");
    let (ok, seen) =
        refused("q: Query<&Children>) { for c in &q { let _ = c.iter().count() + c.len(); } }");
    assert!(ok, "{seen}");
}

/// What a game's entity and its children look like: whether it has a
/// `Children` (and how many), and how many of its texts keep a `ChildOf`.
fn family(world: &mut World) -> (Option<usize>, usize, usize) {
    let mut parents = world.query_filtered::<Option<&Children>, (With<Node>, Without<Text>)>();
    let children = parents.single(world).unwrap().map(|c| c.len());
    let mut texts = world.query::<(&Text, Option<&ChildOf>)>();
    let all = texts.iter(world).count();
    let kept = texts.iter(world).filter(|(_, c)| c.is_some()).count();
    (children, all, kept)
}

/// A mod may insert an empty `Children` on a game's entity: as in Bevy,
/// it replaces the entity's children, whose `ChildOf` goes (they stay,
/// parentless). Not refused, since Bevy allows it.
#[test]
fn an_empty_children_strips_the_children_as_in_bevy() {
    let spawn = |world: &mut World| {
        world.spawn((Node::default(), children![Text::new("a"), Text::new("b")]));
    };
    // Bevy itself.
    let mut bevy = World::new();
    spawn(&mut bevy);
    let parent = bevy
        .query_filtered::<Entity, (With<Node>, Without<Text>)>()
        .single(&bevy)
        .unwrap();
    // (The mod's system inserts it each frame: the second finds no
    // children, and stays.)
    bevy.entity_mut(parent).insert(Children::default());
    bevy.entity_mut(parent).insert(Children::default());
    let expected = family(&mut bevy);
    assert_eq!(expected.1, 2);
    assert_eq!(expected.2, 0);

    let mut app = game();
    spawn(app.world_mut());
    let loaded_reports = load(
        &mut app,
        "use bevy::prelude::*;\n\
         fn strip(nodes: Query<Entity, (With<Node>, Without<Text>)>, mut commands: Commands) {\n\
             for e in &nodes { commands.entity(e).insert(Children::default()); }\n\
         }\n\
         pub fn plugin(app: &mut App) { app.add_systems(Update, strip); }\n",
    );
    assert!(loaded(&loaded_reports), "{loaded_reports:?}");
    app.update();
    app.update();
    let failed = reports(&mut app);
    assert!(failed.is_empty(), "{failed:?}");
    assert_eq!(family(app.world_mut()), expected);
}

/// What the host keeps from mods: a [`HiddenFromMods`] entity isn't in
/// their queries, and a call putting an entity under it, or under another
/// mod's [`OwnedByMod`] one, or despawning either, is refused before its
/// commands apply. The owner may put its own under its entity.
#[test]
fn a_mod_cant_reach_what_the_host_keeps() {
    use oxeon::{HiddenFromMods, OwnedByMod};
    let mut app = game();
    let hidden = app
        .world_mut()
        .spawn((Text::new("secret"), HiddenFromMods))
        .id();
    let theirs = app
        .world_mut()
        .spawn((Node::default(), OwnedByMod("other.ox".to_owned())))
        .id();
    let mine = app
        .world_mut()
        .spawn((Node::default(), OwnedByMod("panel.ox".to_owned())))
        .id();
    let source = format!(
        "use bevy::prelude::*;\n\
         fn look(texts: Query<&Text>) {{ let mut n = 0; for _ in &texts {{ n += 1; }} info!(\"texts {{}}\", n); }}\n\
         fn under_hidden(mut commands: Commands) {{ commands.spawn((Text::new(\"a\"), ChildOf(Entity::from_bits({h})))); }}\n\
         fn under_theirs(mut commands: Commands) {{ commands.spawn((Text::new(\"b\"), ChildOf(Entity::from_bits({t})))); }}\n\
         fn despawn_hidden(mut commands: Commands) {{ commands.entity(Entity::from_bits({h})).despawn(); }}\n\
         fn despawn_mine(mut commands: Commands) {{ commands.entity(Entity::from_bits({m})).despawn(); }}\n\
         fn setup(mut commands: Commands) {{ commands.spawn((Text::new(\"mine\"), ChildOf(Entity::from_bits({m})))); }}\n\
         pub fn plugin(app: &mut App) {{ app.add_systems(Startup, setup).add_systems(Update, (look, under_hidden, under_theirs, despawn_hidden, despawn_mine)); }}\n",
        h = hidden.to_bits(),
        t = theirs.to_bits(),
        m = mine.to_bits(),
    );
    let mut seen = load(&mut app, &source);
    assert!(loaded(&seen), "{seen:?}");
    let mut lines = logs(&mut app);
    for _ in 0..3 {
        app.update();
        seen.extend(reports(&mut app));
        lines.extend(logs(&mut app));
    }
    let mut failed: Vec<String> = seen
        .iter()
        .filter_map(|r| match r {
            ModReport::Failed(f) => {
                assert!(f.error.contains("out of this mod's reach"), "{f:?}");
                Some(f.system.clone())
            }
            _ => None,
        })
        .collect();
    failed.sort();
    assert_eq!(
        failed,
        [
            "despawn_hidden",
            "despawn_mine",
            "under_hidden",
            "under_theirs"
        ]
    );
    assert!(lines.iter().all(|l| l == "texts 1"), "{lines:?}");
    let world = app.world_mut();
    assert!(world.get_entity(hidden).is_ok() && world.get_entity(mine).is_ok());
    assert!(world.get::<Children>(hidden).is_none());
    assert!(world.get::<Children>(theirs).is_none());
    assert_eq!(world.get::<Children>(mine).map(|c| c.len()), Some(1));
}

/// The other ways in to another mod's entity, each refused: an empty
/// `Children` inserted on it (which would strip its children), a `ChildOf`
/// inserted on it (moving it) or on an entity of the mod's own naming it,
/// a bundle joining a `ChildOf` to it, and observing it; and the owner
/// moving its own root. Nothing of theirs changes.
#[test]
fn a_mod_cant_reach_another_mods_entity_any_other_way() {
    use oxeon::OwnedByMod;
    let mut app = game();
    let theirs = app
        .world_mut()
        .spawn((Node::default(), OwnedByMod("other.ox".to_owned())))
        .id();
    let inside = app
        .world_mut()
        .spawn((Text::new("theirs"), ChildOf(theirs)))
        .id();
    let mine = app
        .world_mut()
        .spawn((Node::default(), OwnedByMod("panel.ox".to_owned())))
        .id();
    let free = app.world_mut().spawn(Node::default()).id();
    let source = format!(
        "use bevy::prelude::*;\n\
         fn strip_theirs(mut commands: Commands) {{ commands.entity(Entity::from_bits({t})).insert(Children::default()); }}\n\
         fn move_theirs(mut commands: Commands) {{ commands.entity(Entity::from_bits({t})).insert(ChildOf(Entity::from_bits({f}))); }}\n\
         fn move_inside(mut commands: Commands) {{ commands.entity(Entity::from_bits({i})).insert(ChildOf(Entity::from_bits({f}))); }}\n\
         fn adopt_into_theirs(mut commands: Commands) {{ let e = commands.spawn(Text::new(\"x\")).id(); commands.entity(e).insert(ChildOf(Entity::from_bits({t}))); }}\n\
         fn bundle_into_theirs(mut commands: Commands) {{ commands.entity(Entity::from_bits({f})).insert((Node::default(), ChildOf(Entity::from_bits({t})))); }}\n\
         fn observe_theirs(mut commands: Commands) {{ commands.entity(Entity::from_bits({t})).observe(on_remove); }}\n\
         fn move_mine(mut commands: Commands) {{ commands.entity(Entity::from_bits({m})).insert(ChildOf(Entity::from_bits({f}))); }}\n\
         fn on_remove(_remove: On<Remove<Node>>) {{ info!(\"heard\"); }}\n\
         pub fn plugin(app: &mut App) {{ app.add_systems(Update, (strip_theirs, move_theirs, move_inside, adopt_into_theirs, bundle_into_theirs, observe_theirs, move_mine)); }}\n",
        t = theirs.to_bits(),
        i = inside.to_bits(),
        m = mine.to_bits(),
        f = free.to_bits(),
    );
    let mut seen = load(&mut app, &source);
    assert!(loaded(&seen), "{seen:?}");
    for _ in 0..3 {
        app.update();
        seen.extend(reports(&mut app));
    }
    let mut failed: Vec<String> = seen
        .iter()
        .filter_map(|r| match r {
            ModReport::Failed(f) => {
                assert!(f.error.contains("out of this mod's reach"), "{f:?}");
                Some(f.system.clone())
            }
            _ => None,
        })
        .collect();
    failed.sort();
    failed.dedup();
    assert_eq!(
        failed,
        [
            "adopt_into_theirs",
            "bundle_into_theirs",
            "move_inside",
            "move_mine",
            "move_theirs",
            "observe_theirs",
            "strip_theirs",
        ]
    );
    let world = app.world_mut();
    assert_eq!(
        world.get::<Children>(theirs).map(|c| c.to_vec()),
        Some(vec![inside])
    );
    assert!(world.get::<ChildOf>(theirs).is_none());
    assert!(world.get::<ChildOf>(mine).is_none());
    assert!(world.get::<ChildOf>(free).is_none());
    assert_eq!(
        world.get::<ChildOf>(inside).map(|c| c.parent()),
        Some(theirs)
    );
}

/// Plugin A's panel, as the editor's: an [`OwnedByMod`] node. A builds
/// under it (a node at its start, one added later under that node and then
/// moved within the panel, one made outside and then moved in); B's queries
/// see none of them, so it can't read or write their `Text`, `Node` or
/// `BackgroundColor`, though it still sees and changes the game's own. A
/// sees and changes all of its own.
#[test]
fn another_mods_queries_skip_a_panel() {
    use oxeon::OwnedByMod;
    let mut app = game();
    let root = app
        .world_mut()
        .spawn((
            Node::default(),
            BackgroundColor(Color::WHITE),
            OwnedByMod("a.ox".to_owned()),
        ))
        .id();
    let free = app
        .world_mut()
        .spawn((
            Text::new("free"),
            Node::default(),
            BackgroundColor(Color::WHITE),
        ))
        .id();
    let a = format!(
        "use bevy::prelude::*;\n\
         #[derive(Component)]\n\
         struct Mine(u32);\n\
         fn root() -> Entity {{ Entity::from_bits({r}) }}\n\
         fn setup(mut commands: Commands) {{\n\
             commands.spawn((Mine(1), Text::new(\"a1\"), Node::default(), BackgroundColor(Color::WHITE), ChildOf(root())));\n\
             commands.spawn((Mine(3), Text::new(\"a3\"), Node::default(), BackgroundColor(Color::WHITE)));\n\
         }}\n\
         fn adopt(outside: Query<(Entity, &Mine), Without<ChildOf>>, mut commands: Commands) {{\n\
             for (e, m) in &outside {{ if m.0 == 3 {{ commands.entity(e).insert(ChildOf(root())); }} }}\n\
         }}\n\
         fn grow(placed: Query<(Entity, &Mine, &ChildOf)>, mut commands: Commands) {{\n\
             let mut one = None; let mut two = false;\n\
             for (e, m, p) in &placed {{\n\
                 if m.0 == 1 {{ one = Some(e); }}\n\
                 if m.0 == 2 {{ two = true; if p.parent() != root() {{ commands.entity(e).insert(ChildOf(root())); }} }}\n\
             }}\n\
             if !two {{ if let Some(one) = one {{ commands.spawn((Mine(2), Text::new(\"a2\"), Node::default(), BackgroundColor(Color::WHITE), ChildOf(one))); }} }}\n\
         }}\n\
         fn look(mut texts: Query<&mut Text, With<Mine>>, nodes: Query<&Node>, colors: Query<&BackgroundColor>) {{\n\
             let mut t = 0; for mut text in &mut texts {{ t += 1; if text.as_str() == \"a1\" {{ **text = \"a1 by a\".to_string(); }} }}\n\
             let mut n = 0; for _ in &nodes {{ n += 1; }}\n\
             let mut c = 0; for _ in &colors {{ c += 1; }}\n\
             info!(\"a {{}} {{}} {{}}\", t, n, c);\n\
         }}\n\
         pub fn plugin(app: &mut App) {{ app.add_systems(Startup, setup).add_systems(Update, (adopt, grow, look)); }}\n",
        r = root.to_bits(),
    );
    let b = "use bevy::prelude::*;\n\
         fn peek(mut texts: Query<&mut Text>, mut nodes: Query<&mut Node>, mut colors: Query<&mut BackgroundColor>) {\n\
             let mut t = 0; for mut text in &mut texts { t += 1; **text = \"b wrote\".to_string(); }\n\
             let mut n = 0; for mut node in &mut nodes { n += 1; node.width = px(7); }\n\
             let mut c = 0; for mut color in &mut colors { c += 1; color.0 = Color::BLACK; }\n\
             info!(\"b {} {} {}\", t, n, c);\n\
         }\n\
         pub fn plugin(app: &mut App) { app.add_systems(Update, peek); }\n";
    let mut seen = load_as(&mut app, "a.ox", &a);
    seen.extend(load_as(&mut app, "b.ox", b));
    let mut lines = Vec::new();
    for _ in 0..4 {
        app.update();
        seen.extend(reports(&mut app));
        lines.extend(
            app.world_mut()
                .resource_mut::<bevy_ecs::message::Messages<ModLog>>()
                .drain()
                .map(|l| l.text),
        );
    }
    assert!(
        seen.iter().all(|r| !matches!(r, ModReport::Failed(_))),
        "{seen:?}"
    );
    // B sees the game's node only, from the first frame A's are in place.
    let bs: Vec<&String> = lines.iter().filter(|l| l.starts_with("b ")).collect();
    assert!(!bs.is_empty(), "{lines:?}");
    assert!(bs.iter().all(|l| *l == "b 1 1 1"), "{lines:?}");
    // A sees its three, its root (a node with a colour) and the game's.
    assert_eq!(
        lines
            .iter()
            .rfind(|l| l.starts_with("a "))
            .map(String::as_str),
        Some("a 3 5 5"),
        "{lines:?}"
    );
    let world = app.world_mut();
    assert_eq!(world.get::<Text>(free).map(|t| t.as_str()), Some("b wrote"));
    assert_eq!(world.get::<Node>(free).map(|n| n.width), Some(Val::Px(7.0)));
    assert_eq!(world.get::<Node>(root).map(|n| n.width), Some(Val::Auto));
    assert_eq!(
        world.get::<BackgroundColor>(root).map(|c| c.0),
        Some(Color::WHITE)
    );
    let mut texts: Vec<String> = world
        .query_filtered::<&Text, With<ChildOf>>()
        .iter(world)
        .map(|t| t.as_str().to_owned())
        .collect();
    texts.sort();
    assert_eq!(texts, ["a1 by a", "a2", "a3"]);
    // Each under the root, a2 moved there from under a1.
    let under_root = world.get::<Children>(root).map(|c| c.len());
    assert_eq!(under_root, Some(3));
}

/// Without the editor (no entity marked), a game's mod still parents under
/// the game's entities, moves and despawns them, as before.
#[test]
fn a_game_mod_still_parents_under_the_games_entities() {
    let mut app = game();
    let root = app.world_mut().spawn(Node::default()).id();
    let other = app.world_mut().spawn(Node::default()).id();
    let gone = app.world_mut().spawn((Node::default(), ChildOf(root))).id();
    let source = format!(
        "use bevy::prelude::*;\n\
         fn setup(mut commands: Commands) {{\n\
             commands.spawn((Text::new(\"a\"), ChildOf(Entity::from_bits({r}))));\n\
             commands.entity(Entity::from_bits({o})).insert(ChildOf(Entity::from_bits({r})));\n\
             commands.entity(Entity::from_bits({g})).despawn();\n\
         }}\n\
         fn count(nodes: Query<&Node>) {{ let mut n = 0; for _ in &nodes {{ n += 1; }} info!(\"{{}}\", n); }}\n\
         pub fn plugin(app: &mut App) {{ app.add_systems(Startup, setup).add_systems(Update, count); }}\n",
        r = root.to_bits(),
        o = other.to_bits(),
        g = gone.to_bits(),
    );
    let mut seen = load(&mut app, &source);
    assert!(loaded(&seen), "{seen:?}");
    app.update();
    seen.extend(reports(&mut app));
    assert!(
        !seen.iter().any(|r| matches!(r, ModReport::Failed(_))),
        "{seen:?}"
    );
    let world = app.world_mut();
    assert!(world.get_entity(gone).is_err());
    // Nothing of the editor's isolation is in its world: no resource, no
    // marker component (a world with more iterates in another order).
    let extra: Vec<String> = world
        .components()
        .iter_registered()
        .map(|c| c.1.name().to_string())
        .filter(|n| {
            n.contains("OwnerMarkers") || n.contains("OwnedBy(") || n.ends_with("reach::Owned")
        })
        .collect();
    assert!(extra.is_empty(), "{extra:?}");
    assert_eq!(world.get::<ChildOf>(other).map(|c| c.parent()), Some(root));
    let children = world.get::<Children>(root).unwrap().to_vec();
    assert_eq!(children.len(), 2);
    assert!(children.contains(&other));
    assert!(
        children
            .iter()
            .any(|c| world.get::<Text>(*c).is_some_and(|t| t.0 == "a"))
    );
}

/// A mod can't hide what isn't its own by putting it under its panel: a
/// game entity, nor one under an entity it spawned, moved in with it; nor
/// unhide its panel's nodes by emptying its `Children`. What it spawned it
/// may move in.
#[test]
fn a_mod_cant_hide_the_games_entities_in_its_panel() {
    use oxeon::OwnedByMod;
    let mut app = game();
    let mine = app
        .world_mut()
        .spawn((Node::default(), OwnedByMod("panel.ox".to_owned())))
        .id();
    let inside = app.world_mut().spawn((Node::default(), ChildOf(mine))).id();
    let free = app.world_mut().spawn(Node::default()).id();
    let source = format!(
        "use bevy::prelude::*;\n\
         fn hide_free(mut commands: Commands) {{ commands.entity(Entity::from_bits({f})).insert(ChildOf(Entity::from_bits({m}))); }}\n\
         fn hide_under_inside(mut commands: Commands) {{ commands.entity(Entity::from_bits({f})).insert(ChildOf(Entity::from_bits({i}))); }}\n\
         fn hide_with_mine(mut commands: Commands) {{ let e = commands.spawn(Node::default()).id(); commands.entity(Entity::from_bits({f})).insert(ChildOf(e)); commands.entity(e).insert(ChildOf(Entity::from_bits({m}))); }}\n\
         fn hide_under_new(mut commands: Commands) {{ let e = commands.spawn((Node::default(), ChildOf(Entity::from_bits({m})))).id(); commands.entity(Entity::from_bits({f})).insert(ChildOf(e)); }}\n\
         fn strip_mine(mut commands: Commands) {{ commands.entity(Entity::from_bits({m})).insert(Children::default()); }}\n\
         fn bring_own(mut commands: Commands) {{ let e = commands.spawn(Text::new(\"own\")).id(); let c = commands.spawn((Text::new(\"own child\"), ChildOf(e))).id(); commands.entity(e).insert(ChildOf(Entity::from_bits({m}))); let _ = c; }}\n\
         pub fn plugin(app: &mut App) {{ app.add_systems(Update, (hide_free, hide_under_inside, hide_with_mine, hide_under_new, strip_mine, bring_own)); }}\n",
        m = mine.to_bits(),
        i = inside.to_bits(),
        f = free.to_bits(),
    );
    let mut seen = load(&mut app, &source);
    assert!(loaded(&seen), "{seen:?}");
    for _ in 0..3 {
        app.update();
        seen.extend(reports(&mut app));
    }
    let mut failed: Vec<String> = seen
        .iter()
        .filter_map(|r| match r {
            ModReport::Failed(f) => {
                assert!(f.error.contains("out of this mod's reach"), "{f:?}");
                Some(f.system.clone())
            }
            _ => None,
        })
        .collect();
    failed.sort();
    failed.dedup();
    assert_eq!(
        failed,
        [
            "hide_free",
            "hide_under_inside",
            "hide_under_new",
            "hide_with_mine",
            "strip_mine",
        ]
    );
    let world = app.world_mut();
    assert_eq!(world.get::<ChildOf>(free), None);
    assert_eq!(world.get::<ChildOf>(inside).map(|c| c.parent()), Some(mine));
    // Its own came in, with what's under it.
    let texts = world
        .query_filtered::<&Text, With<ChildOf>>()
        .iter(world)
        .count();
    assert!(texts >= 2, "{texts}");
}

/// A mod can't aim an event, a message or a component's `Entity` field at
/// another mod's nodes (nor the host's): refused before anything applies.
#[test]
fn a_mod_cant_name_another_mods_entity_in_a_value() {
    use oxeon::OwnedByMod;
    let mut app = game();
    let theirs = app
        .world_mut()
        .spawn((Node::default(), OwnedByMod("other.ox".to_owned())))
        .id();
    let inside = app
        .world_mut()
        .spawn((Node::default(), ChildOf(theirs)))
        .id();
    let free = app.world_mut().spawn(Node::default()).id();
    let source = format!(
        "use bevy::prelude::*;\n\
         #[derive(Event)]\n\
         struct Poke {{ to: Entity }}\n\
         #[derive(Message)]\n\
         struct Note {{ to: Entity }}\n\
         #[derive(Component)]\n\
         struct Aim {{ at: Entity }}\n\
         fn trigger_at(mut commands: Commands) {{ commands.trigger(Poke {{ to: Entity::from_bits({t}) }}); }}\n\
         fn write_at(mut notes: MessageWriter<Note>) {{ notes.write(Note {{ to: Entity::from_bits({i}) }}); }}\n\
         fn insert_at(mut commands: Commands) {{ commands.spawn(Aim {{ at: Entity::from_bits({i}) }}); }}\n\
         fn free_ok(mut commands: Commands, mut notes: MessageWriter<Note>) {{ commands.trigger(Poke {{ to: Entity::from_bits({f}) }}); notes.write(Note {{ to: Entity::from_bits({f}) }}); commands.spawn(Aim {{ at: Entity::from_bits({f}) }}); }}\n\
         fn on_poke(_poke: On<Poke>) {{}}\n\
         pub fn plugin(app: &mut App) {{ app.add_message::<Note>().add_observer(on_poke).add_systems(Update, (trigger_at, write_at, insert_at, free_ok)); }}\n",
        t = theirs.to_bits(),
        i = inside.to_bits(),
        f = free.to_bits(),
    );
    let mut seen = load(&mut app, &source);
    assert!(loaded(&seen), "{seen:?}");
    for _ in 0..3 {
        app.update();
        seen.extend(reports(&mut app));
    }
    let mut failed: Vec<String> = seen
        .iter()
        .filter_map(|r| match r {
            ModReport::Failed(f) => {
                assert!(f.error.contains("out of this mod's reach"), "{f:?}");
                Some(f.system.clone())
            }
            _ => None,
        })
        .collect();
    failed.sort();
    failed.dedup();
    assert_eq!(failed, ["insert_at", "trigger_at", "write_at"]);
}

/// `tests/mods/images.ox`, compiled by rustc: the native side of
/// [`images_and_fonts_match_bevys`].
#[path = "mods/images.ox"]
mod images_mod;

/// A handle as the test shows it: its asset's path, Bevy's default
/// handle, or Bevy UI's transparent image.
fn shown<A: bevy_asset::Asset>(world: &World, handle: &bevy_asset::Handle<A>) -> String {
    if *handle == bevy_asset::Handle::default() {
        return "default".to_owned();
    }
    if handle.id().untyped() == bevy_image::TRANSPARENT_IMAGE_HANDLE.id().untyped() {
        return "transparent".to_owned();
    }
    world
        .resource::<bevy_asset::AssetServer>()
        .get_path(handle.id())
        .map_or_else(|| "unnamed".to_owned(), |p| p.to_string())
}

/// A font as the test shows it (handles by path).
fn font_source(world: &World, font: &bevy_text::FontSource) -> String {
    use bevy_text::FontSource;
    match font {
        FontSource::Handle(h) => shown(world, h),
        FontSource::Family(f) => format!("family {f}"),
        FontSource::Families(f) => format!("families {f}"),
        FontSource::List(l) => {
            let all: Vec<String> = l.iter().map(|f| font_source(world, f)).collect();
            format!("[{}]", all.join(", "))
        }
        FontSource::Generic(g) => format!("{g:?}"),
    }
}

/// Each text's entity (sorted by its text): its `ImageNode` and `TextFont`.
fn images_and_fonts(world: &mut World) -> String {
    use bevy_text::TextFont;
    use bevy_ui::widget::ImageNode;
    let mut rows: Vec<String> = world
        .query::<(&Text, Option<&ImageNode>, Option<&TextFont>)>()
        .iter(world)
        .map(|(text, image, font)| {
            let mut row = text.0.clone();
            if let Some(i) = image {
                row.push_str(&format!(
                    " image {} {:?} flip {} {} rect {:?} {:?}",
                    shown(world, &i.image),
                    i.color.to_srgba(),
                    i.flip_x,
                    i.flip_y,
                    i.rect,
                    i.image_mode,
                ));
            }
            if let Some(f) = font {
                row.push_str(&format!(
                    " font {} {:?} {}",
                    font_source(world, &f.font),
                    f.font_size,
                    f.weight.0
                ));
            }
            row
        })
        .collect();
    rows.sort();
    rows.join("\n")
}

/// [`game_with`], with Bevy's images and fonts as assets and
/// `ImageNode` and `TextFont` registered, as Bevy's plugins do.
fn images_game(more: impl FnOnce(&mut App)) -> App {
    game_with(|app| {
        use bevy_asset::AssetApp;
        app.init_asset::<bevy_image::Image>()
            .init_asset::<bevy_text::Font>()
            .register_type::<bevy_ui::widget::ImageNode>()
            .register_type::<bevy_text::TextFont>();
        more(app);
    })
}

/// `ImageNode` (Bevy's constructors and default, whose image is Bevy UI's
/// transparent one; a handle the mod loads) and `TextFont`'s font (a handle,
/// a family, families, a generic family; read and written; lists are
/// [`font_lists_match_bevys`]):
/// what a mod builds and changes is what Bevy builds from the same code
/// compiled by rustc.
#[test]
fn images_and_fonts_match_bevys() {
    let run = |native: bool| {
        let mut app = images_game(|app| {
            if native {
                app.add_plugins(images_mod::plugin);
            }
        });
        if !native {
            let reports = load(&mut app, include_str!("mods/images.ox"));
            assert!(loaded(&reports), "{reports:?}");
        }
        app.update();
        app.update();
        let failed = reports(&mut app);
        assert!(failed.is_empty(), "{failed:?}");
        images_and_fonts(app.world_mut())
    };
    let native = run(true);
    assert_eq!(
        native,
        "bold font fonts/bold.ttf Px(20.0) 400\n\
         bold too font fonts/bold.ttf Rem(1.0) 700\n\
         bold too=handle bold=handle borrowed=handle css=families Arial, sans-serif mono=Monospace \
         named=family Noto Sans sans=family Fira Sans font default Rem(1.0) 400\n\
         borrowed font fonts/bold.ttf Px(12.0) 400\n\
         css font families Arial, sans-serif Rem(1.0) 400\n\
         default transparent=true plain=false image transparent \
         Srgba { red: 0.0, green: 0.0, blue: 1.0, alpha: 1.0 } flip true false rect None Auto \
         font default Rem(1.0) 400\n\
         icon image icon.png Srgba { red: 0.99999994, green: 0.99999994, blue: 0.99999994, alpha: 1.0 } \
         flip false false rect None Auto font default Rem(1.0) 400\n\
         mono font family Mono X Rem(1.0) 400\n\
         named font family Noto Sans Rem(1.0) 400\n\
         red image default Srgba { red: 1.0, green: 0.0, blue: 0.0, alpha: 1.0 } flip true false \
         rect None Auto font default Rem(1.0) 400\n\
         sans font fonts/sans.ttf Rem(1.0) 400\n\
         tiled image icon.png Srgba { red: 0.99999994, green: 0.99999994, blue: 0.99999994, alpha: 1.0 } \
         flip false true rect Some(Rect { min: Vec2(0.0, 0.0), max: Vec2(8.0, 4.0) }) \
         Tiled { tile_x: true, tile_y: false, stretch_value: 2.0 } font default Rem(1.0) 400"
    );
    assert_eq!(run(false), native);
}

/// Loads `systems` (with a `plugin` adding `look` to `Update`) into
/// `app`, runs a frame: its reports, those of loading included.
fn run_look(app: &mut App, systems: &str) -> String {
    let source = format!(
        "use bevy::prelude::*;\n{systems}\n\
         pub fn plugin(app: &mut App) {{ app.add_systems(Update, look); }}\n"
    );
    let mut seen = load(app, &source);
    app.update();
    seen.extend(reports(app));
    format!("{seen:?}")
}

/// `tests/mods/font_lists.ox`, compiled by rustc: the native side of
/// [`font_lists_match_bevys`].
#[path = "mods/font_lists.ox"]
mod font_lists_mod;

/// `FontSource::List` holds `FontSource`s (lists among them): a mod reads
/// the game's lists, nested ones too, changes one in place, wraps a font
/// in a new list and spawns a text with lists nested three deep, holding
/// a handle it loads; what it sees and builds is what Bevy does with the
/// same code compiled by rustc.
#[test]
fn font_lists_match_bevys() {
    let run = |native: bool| {
        let mut app = images_game(|app| {
            if native {
                app.add_plugins(font_lists_mod::plugin);
            }
        });
        if !native {
            let reports = load(&mut app, include_str!("mods/font_lists.ox"));
            assert!(loaded(&reports), "{reports:?}");
        }
        app.update();
        app.update();
        let failed = reports(&mut app);
        assert!(failed.is_empty(), "{failed:?}");
        images_and_fonts(app.world_mut())
    };
    let native = run(true);
    assert_eq!(
        native,
        "generic font [SansSerif, Monospace] Rem(1.0) 400\n\
         generic=[SansSerif, Monospace] list=[family Fira Sans, Monospace] \
         nested=[[families Arial, serif], [], handle] \
         wrap=families Noto Sans font default Rem(1.0) 400\n\
         list font [family Changed, Monospace, default] Rem(1.0) 400\n\
         made font [fonts/sans.ttf, [[family Deep]]] Rem(1.0) 400\n\
         nested font [[families Arial, serif], [], fonts/bold.ttf] Px(14.0) 400\n\
         wrap font [families Noto Sans, [Serif]] Rem(1.0) 400"
    );
    assert_eq!(run(false), native);
}

/// A font of the game's that nests lists deeper than values crossing to
/// mods may ([`oxeon_compiler::layout::MAX_NESTING`] `Vec`s) fails the call
/// that would read it, cleanly (no stack overflow), naming the type, and
/// changes nothing; one as deep as allowed crosses.
#[test]
fn a_font_list_nested_too_deep_fails_the_call() {
    use bevy_text::{FontSource, GenericFontFamily, TextFont};
    let nested = |depth: usize| {
        let mut font = FontSource::Generic(GenericFontFamily::Monospace);
        for _ in 0..depth {
            font = FontSource::List(vec![font]);
        }
        font
    };
    let look = "fn look(q: Query<&TextFont>, mut commands: Commands) {\n\
                    for _ in &q { commands.spawn(Text::new(\"seen\")); }\n\
                }";
    let max = oxeon_compiler::layout::MAX_NESTING;
    for (depth, ok) in [(max, true), (max + 1, false), (200, false)] {
        let mut app = images_game(|_| {});
        let deep = nested(depth);
        app.world_mut()
            .spawn((Text::new("deep"), TextFont::from(deep.clone())));
        let seen = run_look(&mut app, look);
        let mut texts = app.world_mut().query::<(&Text, &TextFont)>();
        let texts: Vec<_> = texts.iter(app.world()).collect();
        if ok {
            assert!(!seen.contains("Failed"), "{seen}");
            assert!(texts.len() > 1, "{seen}");
        } else {
            assert!(
                seen.contains("nests `Vec`s more than 16 deep"),
                "{depth}: {seen}"
            );
            assert_eq!(texts.len(), 1);
            assert_eq!(texts[0].1.font, deep);
        }
    }
}

/// The handles every mod is given are only those the game's declarations
/// name: an id a mod makes up with `Handle::__given` is refused as any
/// other id it wasn't given, and the call changes nothing.
#[test]
fn a_mod_cant_make_up_a_given_handle() {
    let mut app = images_game(|_| {});
    let seen = run_look(
        &mut app,
        "fn look(mut commands: Commands) {\n\
             commands.spawn(ImageNode::new(Handle::__given(13835058055282163713)));\n\
         }",
    );
    assert!(seen.contains("a handle the mod wasn't given"), "{seen}");
    let mut nodes = app.world_mut().query::<&bevy_ui::widget::ImageNode>();
    assert_eq!(nodes.iter(app.world()).count(), 0);
}

/// `tests/mods/slices.ox`, compiled by rustc: the native side of
/// [`odd_slices_match_bevys`].
#[path = "mods/slices.ox"]
mod slices_mod;

/// Sliced and tiled images whose borders, stretch values and corner
/// scales are zero, negative, NaN or infinite: the game runs on, and the
/// nodes are those the same code compiled by rustc makes. (Bevy 0.20
/// checks none of these: `bevy_ui_render`'s `compute_texture_slices` and
/// the sprite material only compute the shader's inputs from them, with
/// no loop or assertion, so a mod may set them as a Rust game may.)
#[test]
fn odd_slices_match_bevys() {
    let run = |native: bool| {
        let mut app = images_game(|app| {
            if native {
                app.add_plugins(slices_mod::plugin);
            }
        });
        if native {
            app.update();
        } else {
            let reports = load(&mut app, include_str!("mods/slices.ox"));
            assert!(loaded(&reports), "{reports:?}");
        }
        for _ in 0..3 {
            app.update();
        }
        let failed = reports(&mut app);
        assert!(failed.is_empty(), "{failed:?}");
        let mut rows: Vec<String> = app
            .world_mut()
            .query::<(&Text, &bevy_ui::widget::ImageNode)>()
            .iter(app.world())
            .map(|(text, image)| format!("{}: {:?}", text.0, image.image_mode))
            .collect();
        rows.sort();
        rows.join("\n")
    };
    let native = run(true);
    assert!(
        native.contains("tiled nan: Tiled { tile_x: true, tile_y: true, stretch_value: NaN }"),
        "{native}"
    );
    assert_eq!(run(false), native);
}

/// What Bevy says when it starts a system taking `system`'s parameters:
/// its panic's message.
fn bevy_refuses<M>(
    system: impl bevy_ecs::schedule::IntoScheduleConfigs<bevy_ecs::system::ScheduleSystem, M>,
) -> String {
    #[derive(Resource, Default)]
    struct Unused;
    let mut app = App::new();
    app.init_resource::<Unused>()
        .init_resource::<native_conflicts::Score>()
        .add_message::<native_conflicts::Hit>()
        .add_systems(bevy_app::Update, system);
    let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| app.update()))
        .expect_err("Bevy refuses the system");
    panic
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| panic.downcast_ref::<&str>().map(|s| s.to_string()))
        .unwrap_or_default()
}

/// The native side of [`conflicting_params_are_refused_as_bevy_refuses_them`].
mod native_conflicts {
    use bevy_ecs::prelude::*;
    #[derive(Resource, Default)]
    pub struct Score;
    #[derive(Message)]
    pub struct Hit;
    #[derive(Component)]
    pub struct Mark;
}

/// Parameters of one system that Bevy refuses together: rustc accepts
/// them, and Bevy panics when it starts the system (error[B0001] for
/// queries, B0002 for resources and messages; checked here on the same
/// parameters). As a mod, the system isn't compiled, with a note naming
/// the parameters, and the rest of the mod loads.
#[test]
fn conflicting_params_are_refused_as_bevy_refuses_them() {
    use native_conflicts::{Hit, Mark, Score};
    let decls = "\n#[derive(Component)] struct Mark;\n\
         #[derive(Resource, Default)] struct Score(u32);\n\
         #[derive(Message)] struct Hit;";
    let pair = |code: &str, data: &str| {
        format!(
            "it takes `a` and `b`, which Bevy refuses together (error[{code}], a panic when the system starts): `b` uses {data} in a way that conflicts with `a`"
        )
    };
    let cases = [
        (
            "a: Query<&mut Text>, b: Query<&mut Text>) {}",
            bevy_refuses(|_a: Query<&mut Text>, _b: Query<&mut Text>| {}),
            "error[B0001]",
            pair("B0001", "`Text`"),
        ),
        (
            "a: Query<&mut Text>, b: Query<&Text>) {}",
            bevy_refuses(|_a: Query<&mut Text>, _b: Query<&Text>| {}),
            "error[B0001]",
            pair("B0001", "`Text`"),
        ),
        (
            "a: Query<&mut Text>, b: Query<&Mark, Changed<Text>>) {}",
            bevy_refuses(|_a: Query<&mut Text>, _b: Query<&Mark, Changed<Text>>| {}),
            "error[B0001]",
            pair("B0001", "`Text`"),
        ),
        (
            "a: Query<&mut Text>, b: Query<&Mark, Added<Text>>) {}",
            bevy_refuses(|_a: Query<&mut Text>, _b: Query<&Mark, Added<Text>>| {}),
            "error[B0001]",
            pair("B0001", "`Text`"),
        ),
        // Disjoint on one side only: still the same entities.
        (
            "a: Query<&mut Text, Without<Mark>>, b: Query<&mut Text>) {}",
            bevy_refuses(|_a: Query<&mut Text, Without<Mark>>, _b: Query<&mut Text>| {}),
            "error[B0001]",
            pair("B0001", "`Text`"),
        ),
        (
            "a: ResMut<Score>, b: Res<Score>) {}",
            bevy_refuses(|_a: ResMut<Score>, _b: Res<Score>| {}),
            "error[B0002]",
            pair("B0002", "the resource `Score`"),
        ),
        (
            "a: ResMut<Score>, b: ResMut<Score>) {}",
            bevy_refuses(|_a: ResMut<Score>, _b: ResMut<Score>| {}),
            "error[B0002]",
            pair("B0002", "the resource `Score`"),
        ),
        (
            "a: MessageReader<Hit>, b: MessageWriter<Hit>) {}",
            bevy_refuses(|_a: MessageReader<Hit>, _b: MessageWriter<Hit>| {}),
            "error[B0002]",
            pair("B0002", "`Hit` messages"),
        ),
        (
            "a: Query<(&mut Text, &Text)>) {}",
            bevy_refuses(|_a: Query<(&mut Text, &Text)>| {}),
            "conflicts with a previous access in this query",
            "it takes `a`, a query whose `&Text` conflicts with a previous access in this query, which Bevy refuses (it panics when the system starts): query `Text` once".to_owned(),
        ),
    ];
    for (body, bevy, says, note) in cases {
        assert!(bevy.contains(says), "{body}: Bevy says {bevy}");
        let (ok, seen) = refused(&format!("{body}{decls}"));
        assert!(
            !ok && seen.contains("Loaded")
                && seen.contains(&format!("`look` isn't compiled to WebAssembly yet: {note}")),
            "{body}\n{seen}"
        );
    }
}

/// The resources the host's own system parameters read (`Time`,
/// `AssetServer`; its others aren't known to mods) can't be taken from it
/// by a mod: `ResMut<Time>` is a copy and `ResMut<AssetServer>` nothing,
/// and a mod's queries skip resources' entities (`Without<IsResource>`),
/// so `Query<&mut Time>` beside them never conflicts and Bevy never
/// panics.
#[test]
fn the_hosts_own_params_cant_conflict() {
    for body in [
        "a: ResMut<ModMessages>) {}",
        "a: ResMut<AppTypeRegistry>) {}",
        "a: ResMut<ModFailurePolicy>) {}",
    ] {
        let (ok, seen) = refused(body);
        assert!(
            !ok && seen.contains("it uses a type that isn't known yet"),
            "{body}\n{seen}"
        );
    }
    let mut app = game_with(|app| {
        app.init_resource::<bevy_time::Time>();
    });
    let reports = load(
        &mut app,
        "use bevy::prelude::*;\n\
         fn look(t: ResMut<Time>, a: ResMut<AssetServer>, q: Query<&mut Time>, r: Query<(Entity, &mut AssetServer)>) {\n\
         let mut n = 0; for _ in &q { n += 1; } for _ in &r { n += 1; } info!(\"{} {}\", t.delta_secs(), n); }\n\
         pub fn plugin(app: &mut App) { app.add_systems(Update, look); }\n",
    );
    assert!(loaded(&reports), "{reports:?}");
    app.update();
    app.update();
    let failed: Vec<_> = app
        .world_mut()
        .resource_mut::<bevy_ecs::message::Messages<ModReport>>()
        .drain()
        .filter(|r| matches!(r, ModReport::Failed(_)))
        .collect();
    assert!(failed.is_empty(), "{failed:?}");
}

/// `tests/mods/disjoint.ox`, compiled by rustc: the native side of
/// [`disjoint_params_match_bevys`].
#[path = "mods/disjoint.ox"]
mod disjoint_mod;

/// Parameters Bevy lets meet in one system (`&mut Text` queries apart by
/// `With`/`Without`, read-only queries, two `Res` of one resource) run as
/// a mod as they do in Bevy.
#[test]
fn disjoint_params_match_bevys() {
    let run = |native: bool| {
        let mut app = game_with(|app| {
            if native {
                app.add_plugins(disjoint_mod::plugin);
            }
        });
        if native {
            app.update();
        } else {
            let reports = load(&mut app, include_str!("mods/disjoint.ox"));
            assert!(loaded(&reports), "{reports:?}");
        }
        app.update();
        app.update();
        tree(app.world_mut())
    };
    let native = run(true);
    assert_eq!(native, "cold...\nhot666\n");
    assert_eq!(run(false), native);
}

/// What `tests/mods/captures.ox` says when compiled by rustc (its
/// `use super::say`), in order.
static SAID: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

fn say(s: String) {
    SAID.lock().unwrap_or_else(|e| e.into_inner()).push(s);
}

/// `tests/mods/captures.ox`, compiled by rustc: the native side of
/// [`owned_captures_match_bevys`].
#[cfg(feature = "ui")]
#[path = "mods/captures.ox"]
mod captures_mod;

/// Closure observers capturing a `String`, `Vec`s and `Box`es by move:
/// each press changes them and they're kept for the next; each
/// observer's are dropped once, when its entity is despawned by the
/// mod's command or by the game, or (the mod unloaded) its observer
/// goes, as Bevy drops a Rust closure's with its observer.
#[test]
#[cfg(feature = "ui")]
fn owned_captures_match_bevys() {
    use bevy_ui_widgets::Activate;
    let run = |native: bool| {
        let mut app = game_with(|app| {
            if native {
                app.add_plugins(captures_mod::plugin);
            }
        });
        let said = |app: &mut App| {
            if native {
                std::mem::take(&mut *SAID.lock().unwrap_or_else(|e| e.into_inner()))
            } else {
                logs(app)
            }
        };
        if !native {
            let source = include_str!("mods/captures.ox")
                .replace("use super::say;", "fn say(s: String) { info!(\"{s}\"); }");
            let reports = load_as(&mut app, "captures.ox", &source);
            assert!(loaded(&reports), "{reports:?}");
        }
        app.update();
        app.update();
        let mut out = said(&mut app);
        let button = |app: &mut App, i: u32| {
            let world = app.world_mut();
            let mut q = world.query::<(Entity, &Text)>();
            q.iter(world)
                .find(|(_, t)| t.0 == format!("button {i}"))
                .map(|(e, _)| e)
        };
        for i in [0, 1, 0, 0, 2] {
            let e = button(&mut app, i).expect("the button");
            app.world_mut().trigger(Activate { entity: e });
            app.update();
            out.push(format!("-- pressed {i}"));
            out.extend(said(&mut app));
        }
        assert!(button(&mut app, 0).is_none(), "despawned by its observer");
        let e = button(&mut app, 1).expect("the button");
        app.world_mut().despawn(e);
        app.update();
        out.push("-- the game despawned 1".to_owned());
        out.extend(said(&mut app));
        if native {
            let e = button(&mut app, 2).expect("the button");
            app.world_mut().despawn(e);
        } else {
            app.world_mut().write_message(UnloadMod {
                name: "captures.ox".to_owned(),
            });
        }
        // (Unloading takes a few frames: the source's asset goes first.)
        out.push("-- gone".to_owned());
        for _ in 0..4 {
            app.update();
            out.extend(said(&mut app));
        }
        out
    };
    let native = run(true);
    assert_eq!(
        native,
        [
            "-- pressed 0",
            "button 0 pressed: [1]",
            "-- pressed 1",
            "button 1 pressed: [11]",
            "-- pressed 0",
            "drop button 0 last 0",
            "button 0 pressed: [1, 3]",
            "-- pressed 0",
            "drop button 0 last 1",
            "button 0 pressed: [1, 3, 5]",
            "drop button 0 after [1, 3, 5]",
            "drop button 0 press 0",
            "drop button 0 press 1",
            "drop button 0 press 2",
            "drop button 0 last 2",
            "-- pressed 2",
            "button 2 pressed: [21]",
            "-- the game despawned 1",
            "drop button 1 after [11]",
            "drop button 1 press 0",
            "drop button 1 last 0",
            "-- gone",
            "drop button 2 after [21]",
            "drop button 2 press 0",
            "drop button 2 last 0",
        ],
        "Bevy's own run"
    );
    assert_eq!(run(false), native);
}

const GRID: &str = r#"
use bevy::prelude::*;

#[derive(Component)]
struct Mine;

fn setup(mut commands: Commands) {
    commands.spawn((
        Mine,
        Node {
            display: Display::Grid,
            grid_template_columns: vec![GridTrack::px(40.0), GridTrack::flex(1.0), GridTrack::auto()],
            grid_template_rows: RepeatedGridTrack::fr(3, 2.0),
            grid_auto_rows: GridTrack::min_content(),
            grid_auto_columns: vec![GridTrack::minmax(MinTrackSizingFunction::Px(10.0), MaxTrackSizingFunction::Fraction(1.0))],
            grid_row: GridPlacement::start_span(2, 3),
            grid_column: GridPlacement::end(-1),
            grid_auto_flow: GridAutoFlow::ColumnDense,
            ..default()
        },
    ));
    commands.spawn((
        Mine,
        Node {
            grid_template_columns: vec![
                RepeatedGridTrack::repeat_many(GridTrackRepetition::AutoFill, vec![GridTrack::percent(10.0), GridTrack::fit_content_px(30.0)]),
                RepeatedGridTrack::px(2, 5.0),
                GridTrack::max_content(),
                RepeatedGridTrack::em(3u16, 1.5),
                RepeatedGridTrack::repeat_many(GridTrackRepetition::AutoFit, vec![GridTrack::vmin(2.0), GridTrack::rem(1.0)]),
            ],
            grid_row: GridPlacement::span(2).set_start(-2),
            ..default()
        },
    ));
}

fn read(nodes: Query<&Node, Without<Mine>>) {
    for node in &nodes {
        info!("columns {:?}", node.grid_template_columns);
        info!("rows {:?}", node.grid_template_rows);
        info!("auto {:?} {:?}", node.grid_auto_rows, node.grid_auto_columns);
        info!("place {:?} {:?} {:?} {:?} {:?}", node.grid_row, node.grid_column, node.grid_row.get_start(), node.grid_row.get_span(), node.grid_column.get_end());
        info!("default {:?}", Node::default().grid_row == GridPlacement::DEFAULT);
    }
}

fn shift(mut nodes: Query<&mut Node, Without<Mine>>) {
    for mut node in &mut nodes {
        node.grid_row = node.grid_row.set_span(4);
        if node.grid_template_rows.len() == 1 {
            node.grid_template_rows.push(RepeatedGridTrack::auto(2));
        }
        node.grid_auto_columns.clear();
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, setup).add_systems(Update, (read, shift).chain());
}
"#;

/// A mod builds grid `Node`s with Bevy's constructors, and they're Bevy's
/// values; it reads a game's grid as Bevy's `Debug` shows it, and changes
/// it through `&mut Node`.
#[test]
fn grids_match_bevys() {
    use bevy_ui::{
        Display, GridAutoFlow, GridPlacement, GridTrack, GridTrackRepetition,
        MaxTrackSizingFunction, MinTrackSizingFunction, RepeatedGridTrack,
    };
    let mut app = game();
    let games = Node {
        display: Display::Grid,
        grid_template_columns: vec![
            RepeatedGridTrack::flex(3, 1.0),
            GridTrack::vw(5.0),
            RepeatedGridTrack::repeat_many(
                GridTrackRepetition::AutoFit,
                vec![GridTrack::vh(10.0), GridTrack::vmax(3.0)],
            ),
        ],
        grid_template_rows: RepeatedGridTrack::px(2, 20.0),
        grid_auto_rows: vec![],
        grid_auto_columns: vec![GridTrack::fit_content_percent(50.0)],
        grid_row: GridPlacement::start_end(1, -1),
        grid_column: GridPlacement::start(2),
        ..Default::default()
    };
    let e = app.world_mut().spawn(games.clone()).id();
    let reports = load(&mut app, GRID);
    assert!(loaded(&reports), "{reports:?}");
    // (Its first read is before its first write.)
    let mut seen = logs(&mut app);
    app.update();
    seen.extend(logs(&mut app));
    for line in [
        format!("columns {:?}", games.grid_template_columns),
        format!("rows {:?}", games.grid_template_rows),
        format!(
            "auto {:?} {:?}",
            games.grid_auto_rows, games.grid_auto_columns
        ),
        format!(
            "place {:?} {:?} {:?} {:?} {:?}",
            games.grid_row,
            games.grid_column,
            games.grid_row.get_start(),
            games.grid_row.get_span(),
            games.grid_column.get_end()
        ),
        "default true".to_owned(),
    ] {
        assert!(seen.contains(&line), "no `{line}` in {seen:?}");
    }

    let world = app.world_mut();
    let mine: Vec<Node> = world
        .query::<(Entity, &Node)>()
        .iter(world)
        .filter(|(x, _)| *x != e)
        .map(|(_, n)| n.clone())
        .collect();
    assert_eq!(mine.len(), 2, "{mine:?}");
    let first = Node {
        display: Display::Grid,
        grid_template_columns: vec![GridTrack::px(40.0), GridTrack::flex(1.0), GridTrack::auto()],
        grid_template_rows: RepeatedGridTrack::fr(3, 2.0),
        grid_auto_rows: GridTrack::min_content(),
        grid_auto_columns: vec![GridTrack::minmax(
            MinTrackSizingFunction::Px(10.0),
            MaxTrackSizingFunction::Fraction(1.0),
        )],
        grid_row: GridPlacement::start_span(2, 3),
        grid_column: GridPlacement::end(-1),
        grid_auto_flow: GridAutoFlow::ColumnDense,
        ..Default::default()
    };
    let second = Node {
        grid_template_columns: vec![
            RepeatedGridTrack::repeat_many(
                GridTrackRepetition::AutoFill,
                vec![GridTrack::percent(10.0), GridTrack::fit_content_px(30.0)],
            ),
            RepeatedGridTrack::px(2, 5.0),
            GridTrack::max_content(),
            RepeatedGridTrack::em(3u16, 1.5),
            RepeatedGridTrack::repeat_many(
                GridTrackRepetition::AutoFit,
                vec![GridTrack::vmin(2.0), GridTrack::rem(1.0)],
            ),
        ],
        grid_row: GridPlacement::span(2).set_start(-2),
        ..Default::default()
    };
    assert!(mine.contains(&first), "{mine:#?}");
    assert!(mine.contains(&second), "{mine:#?}");

    // The mod's write through `&mut Node`.
    let node = app.world().get::<Node>(e).expect("the node").clone();
    let mut rows = games.grid_template_rows.clone();
    rows.push(RepeatedGridTrack::auto(2));
    assert_eq!(
        node,
        Node {
            grid_row: games.grid_row.set_span(4),
            grid_template_rows: rows,
            grid_auto_columns: vec![],
            ..games
        }
    );
}

/// A zero grid line or span panics, as Bevy's constructors do.
#[test]
fn a_zero_grid_placement_panics() {
    let mut app = game();
    app.insert_resource(ModFailurePolicy::Always(FailureAction::DisableMod));
    let mut seen = load(
        &mut app,
        "use bevy::prelude::*;\n\
         fn place(mut commands: Commands) { commands.spawn(Node { grid_row: GridPlacement::span(0), ..default() }); }\n\
         pub fn plugin(app: &mut App) { app.add_systems(Update, place); }\n",
    );
    app.update();
    seen.extend(reports(&mut app));
    let seen = format!("{seen:?}");
    assert!(
        seen.contains("Invalid span value of 0.: InvalidZeroSpan"),
        "{seen}"
    );
}
