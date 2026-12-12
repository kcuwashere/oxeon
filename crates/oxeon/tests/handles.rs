//! Handles across the bridge: the game's `Handle<A>` fields, and
//! `AssetServer::load` in mods.

use std::time::Duration;

use bevy_app::{App, TaskPoolPlugin};
use bevy_asset::{Asset, AssetApp, AssetPlugin, AssetServer, Handle};
use bevy_ecs::prelude::*;
use bevy_reflect::{Reflect, TypePath};
use bevy_time::{TimePlugin, TimeUpdateStrategy};
use oxeon::prelude::*;

/// An asset of the game's (no loader: only handles and paths matter here).
#[derive(Asset, TypePath)]
struct Picture;

#[derive(Component, Reflect)]
#[reflect(Component)]
struct Badge {
    picture: Handle<Picture>,
    spare: Option<Handle<Picture>>,
    all: Vec<Handle<Picture>>,
    turns: u32,
}

fn game() -> App {
    let mut app = App::new();
    app.add_plugins((
        TaskPoolPlugin::default(),
        TimePlugin,
        AssetPlugin::default(),
        OxeonPlugin::default(),
    ))
    .init_asset::<Picture>()
    .expose_to_mods::<Badge>()
    .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(
        100,
    )));
    app.finish();
    app.cleanup();
    app
}

/// Loads a mod from text; the reports until it loaded (and the frame's
/// others).
fn load(app: &mut App, source: &str) -> Vec<ModReport> {
    app.world_mut().write_message(LoadModSource {
        name: "handles.ox".to_owned(),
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
        if seen.iter().any(|r| matches!(r, ModReport::Loaded { .. })) {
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

fn path(app: &App, handle: &Handle<Picture>) -> Option<String> {
    app.world()
        .resource::<AssetServer>()
        .get_path(handle.id())
        .map(|p| p.to_string())
}

const SWAPPER: &str = r#"
fn spawn(mut commands: Commands, assets: Res<AssetServer>) {
    commands.spawn(Badge { picture: assets.load("c.pic"), spare: None, all: Vec::new(), turns: 0 });
}

fn swap(mut q: Query<&mut Badge>, assets: Res<AssetServer>) {
    for mut b in &mut q {
        if b.turns > 0 {
            continue;
        }
        b.turns += 1;
        let a: Handle<Picture> = assets.load("a.pic");
        info!("{} {} {}", b.picture == a, b.picture == Handle::default(), b.all.len());
        let old = b.picture.clone();
        b.spare = Some(old.clone());
        b.picture = assets.load("b.pic");
        b.all.push(old);
        b.all.push(Handle::default());
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, spawn);
    app.add_systems(Update, swap);
}
"#;

/// A mod compares the game's handles with ones it loads (the same path
/// gives an equal handle), moves them between fields, `Option`s and
/// `Vec`s, swaps in one it loads, and spawns a component holding one; each
/// comes back as the game's handle to that path.
#[test]
fn handles_cross_both_ways() {
    let mut app = game();
    let a = app
        .world()
        .resource::<AssetServer>()
        .load::<Picture>("a.pic");
    let game_side = app
        .world_mut()
        .spawn(Badge {
            picture: a.clone(),
            spare: None,
            all: Vec::new(),
            turns: 0,
        })
        .id();
    let unnamed = app
        .world_mut()
        .spawn(Badge {
            picture: Handle::default(),
            spare: None,
            all: Vec::new(),
            turns: 0,
        })
        .id();
    load(&mut app, SWAPPER);
    let mut lines = logs(&mut app);
    for _ in 0..3 {
        app.update();
        lines.extend(logs(&mut app));
    }
    lines.sort();
    // The game's `a.pic`, the default handle, and the mod's own (`c.pic`).
    assert_eq!(lines, ["false false 0", "false true 0", "true false 0"]);

    let badge = app.world().get::<Badge>(game_side).unwrap();
    assert_eq!(path(&app, &badge.picture).as_deref(), Some("b.pic"));
    assert_eq!(badge.spare.as_ref(), Some(&a), "the game's own handle");
    assert_eq!(badge.all.len(), 2);
    assert_eq!(badge.all[0], a);
    assert_eq!(badge.all[1], Handle::default());
    assert_eq!(badge.turns, 1);

    let badge = app.world().get::<Badge>(unnamed).unwrap();
    assert_eq!(badge.spare, Some(Handle::default()));
    assert_eq!(path(&app, &badge.picture).as_deref(), Some("b.pic"));

    let mut q = app.world_mut().query::<(Entity, &Badge)>();
    let spawned: Vec<Handle<Picture>> = q
        .iter(app.world())
        .filter(|(e, _)| ![game_side, unnamed].contains(e))
        .map(|(_, b)| b.spare.clone().expect("swapped"))
        .collect();
    assert_eq!(spawned.len(), 1);
    assert_eq!(path(&app, &spawned[0]).as_deref(), Some("c.pic"));
}

/// The game's handles without a path cross too, and come back the same.
#[test]
fn handles_without_a_path_come_back() {
    let mut app = game();
    let added = app
        .world_mut()
        .resource_mut::<bevy_asset::Assets<Picture>>()
        .add(Picture);
    let e = app
        .world_mut()
        .spawn(Badge {
            picture: added.clone(),
            spare: None,
            all: Vec::new(),
            turns: 0,
        })
        .id();
    load(
        &mut app,
        "fn keep(mut q: Query<&mut Badge>) { for mut b in &mut q { b.all.push(b.picture.clone()); b.spare = Some(b.picture.clone()); } }\n\
         pub fn plugin(app: &mut App) { app.add_systems(Update, keep); }",
    );
    app.update();
    let badge = app.world().get::<Badge>(e).unwrap();
    assert_eq!(badge.spare.as_ref(), Some(&added));
    assert!(!badge.all.is_empty() && badge.all.iter().all(|h| *h == added));
}

/// A mod loads only from the game's assets: not a path outside them,
/// and not another asset source.
#[test]
fn loads_outside_the_games_assets_are_refused() {
    for (path, why) in [
        ("../secret.pic", "is outside the game's assets"),
        ("/etc/passwd", "is outside the game's assets"),
        ("http://example.com/a.pic", "names an asset source"),
    ] {
        let mut app = game();
        let reports = load(
            &mut app,
            &format!(
                "fn go(mut commands: Commands, assets: Res<AssetServer>) {{\n\
                 commands.spawn(Badge {{ picture: assets.load(\"{path}\"), spare: None, all: Vec::new(), turns: 0 }});\n\
                 }}\n\
                 pub fn plugin(app: &mut App) {{ app.add_systems(Update, go); }}"
            ),
        );
        let mut seen = reports;
        for _ in 0..2 {
            app.update();
            seen.extend(
                app.world_mut()
                    .resource_mut::<bevy_ecs::message::Messages<ModReport>>()
                    .drain(),
            );
        }
        assert!(
            seen.iter()
                .any(|r| matches!(r, ModReport::Failed(f) if f.error.contains(why))),
            "{path}: {seen:?}"
        );
        let mut q = app.world_mut().query::<&Badge>();
        assert_eq!(q.iter(app.world()).count(), 0, "nothing spawned");
    }
}

/// A call that fails loads nothing: its loads are checked before any
/// starts (a later path refused leaves the earlier unloaded), and those
/// of a call whose commands then fail aren't kept.
#[test]
fn a_failed_call_keeps_no_loads() {
    for (body, why) in [
        (
            "let a: Handle<Picture> = assets.load(\"early.pic\");\n\
             let b: Handle<Picture> = assets.load(\"../late.pic\");",
            "is outside the game's assets",
        ),
        (
            "let p: Handle<Picture> = assets.load(\"early.pic\");\n\
             commands.spawn((Badge { picture: p.clone(), spare: None, all: Vec::new(), turns: 0 }, Badge { picture: p, spare: None, all: Vec::new(), turns: 0 }));",
            "twice",
        ),
    ] {
        let mut app = game();
        let mut seen = load(
            &mut app,
            &format!(
                "fn go(mut commands: Commands, assets: Res<AssetServer>) {{\n{body}\n}}\n\
                 pub fn plugin(app: &mut App) {{ app.add_systems(Update, go); }}"
            ),
        );
        for _ in 0..3 {
            app.update();
            seen.extend(
                app.world_mut()
                    .resource_mut::<bevy_ecs::message::Messages<ModReport>>()
                    .drain(),
            );
        }
        assert!(
            seen.iter()
                .any(|r| matches!(r, ModReport::Failed(f) if f.error.contains(why))),
            "{body}: {seen:?}"
        );
        assert!(
            app.world()
                .resource::<AssetServer>()
                .get_handle_untyped("early.pic")
                .is_none(),
            "{body}"
        );
    }
}

/// The bindings declare the asset type and the handles as they are.
#[test]
fn bindings_declare_handles() {
    let app = game();
    let bindings = app.world().resource::<oxeon::OxeonBindings>();
    let text = &bindings.declarations;
    assert!(
        text.contains("pub struct Picture { unused: u8 }\nimpl Asset for Picture {}"),
        "{text}"
    );
    assert!(
        text.contains(
            "pub struct Badge {\n    pub picture: Handle<Picture>,\n    pub spare: Option<Handle<Picture>>,\n    pub all: Vec<Handle<Picture>>,\n    pub turns: u32,\n}"
        ),
        "{text}"
    );
    assert!(bindings.assets.contains_key("Picture"));
}

/// A mod's own resource holds a handle (its id) from one call to the next
/// and across a hot reload, and gives it to the game's component later.
#[test]
fn mods_keep_handles_in_their_own_types() {
    let mut app = game();
    let keeper = |spawn: &str| {
        format!(
            "#[derive(Resource, Default)]\n\
             struct Kept {{ picture: Handle<Picture>, loaded: bool }}\n\
             fn keep(mut kept: ResMut<Kept>, assets: Res<AssetServer>, mut commands: Commands) {{\n\
                 if !kept.loaded {{ kept.picture = assets.load(\"kept.pic\"); kept.loaded = true; return; }}\n\
                 {spawn}\n\
             }}\n\
             pub fn plugin(app: &mut App) {{ app.init_resource::<Kept>(); app.add_systems(Update, keep); }}"
        )
    };
    load(&mut app, &keeper(""));
    app.update();
    // The new version spawns what the resource holds: the handle the old
    // one loaded.
    load(
        &mut app,
        &keeper(
            "commands.spawn(Badge { picture: kept.picture.clone(), spare: None, all: Vec::new(), turns: 9 });",
        ),
    );
    app.update();
    let mut q = app.world_mut().query::<&Badge>();
    let pictures: Vec<Handle<Picture>> = q.iter(app.world()).map(|b| b.picture.clone()).collect();
    assert!(!pictures.is_empty());
    for p in &pictures {
        assert_eq!(path(&app, p).as_deref(), Some("kept.pic"));
    }
}
