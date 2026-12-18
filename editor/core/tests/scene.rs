//! Keeping edits (`docs/editor/API.md`, "Keeping edits"): a game loads its
//! scene file with Bevy's own loader; the editor keeps an edit in the file,
//! and the next run of the game starts with it.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use bevy_app::{App, AppExit, ScheduleRunnerPlugin, Startup, TaskPoolPlugin, Update};
use bevy_asset::{AssetApp, AssetPlugin, AssetServer, Assets};
use bevy_ecs::prelude::*;
use bevy_image::Image;
use bevy_reflect::Reflect;
use bevy_sprite::Sprite;
use bevy_transform::components::Transform;
use bevy_world_serialization::{DynamicWorldRoot, WorldSerializationPlugin};
use oxeon_editor::{ApiError, Editor, EditorGrant, Plugin};
use oxeon_editor_companion::{CompanionAddress, OxeonEditorCompanion, StableId};
use serde_json::{Value, json};

const TOKEN: &str = "scene-test-token-42";
const TRANSFORM: &str = "bevy_transform::components::transform::Transform";

/// A component with what JSON can't tell apart: a tuple, an option, an
/// enum.
#[derive(Component, Reflect, Default)]
#[reflect(Component)]
struct Look {
    size: (u32, u32),
    tint: Option<f32>,
    shape: Shape,
}

#[derive(Reflect, Default, PartialEq, Debug)]
enum Shape {
    #[default]
    Round,
    Square(u32),
}

const LOOK: &str = "scene::Look";

/// A component the game doesn't register for reflection: the editor can't
/// read it, so it can't move it into the scene file.
#[derive(Component)]
struct Marker;

#[derive(Resource, Reflect, Default)]
#[reflect(Resource)]
struct Speed(f32);

/// A resource the game's code inserts, which the scene file doesn't have
/// until an edit of it is kept.
#[derive(Resource, Reflect)]
#[reflect(Resource)]
struct Rules {
    lives: u32,
    title: String,
}

impl Default for Rules {
    fn default() -> Self {
        Rules {
            lives: 3,
            title: "dodge".to_owned(),
        }
    }
}

/// The scene file as the game's developer wrote it: Bevy's format, with a
/// resource, two entities with stable ids, and comments.
const LEVEL: &str = r#"(
  resources: {
    "scene::Speed": (2.5),
  },
  // The ball, then the wall.
  entities: {
    7: (
      components: {
        "oxeon_editor_companion::StableId": ("wall"),
        "bevy_transform::components::transform::Transform": (
          translation: (5.0, 0.0, 0.0),
          rotation: (0.0, 0.0, 0.0, 1.0),
          scale: (1.0, 1.0, 1.0),
        ),
      },
    ),
    3: (
      components: {
        "scene::Look": (size: (2, 3), tint: None, shape: Round),
        "bevy_transform::components::transform::Transform": (
          translation: (0.0, 1.0, 0.0),
          rotation: (0.0, 0.0, 0.0, 1.0),
          scale: (1.0, 1.0, 1.0),
        ),
        "oxeon_editor_companion::StableId": ("ball"),
      },
    ),
  },
)"#;

/// A running game, stopped when dropped.
struct Game {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    /// The entity the game's code spawns without a stable id, as Bevy
    /// displays it.
    unnamed: String,
    /// Two sprites the game's code spawns: one whose image it loads from
    /// `ship.png`, one whose image it makes at run time.
    ship: String,
    drawn: String,
}

impl Drop for Game {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

#[derive(Resource)]
struct Stop(Arc<AtomicBool>);

fn stop(stop: Res<Stop>, mut exit: MessageWriter<AppExit>) {
    if stop.0.load(Ordering::Relaxed) {
        exit.write(AppExit::Success);
    }
}

/// A game whose assets are in `assets`: it loads `level.scn.ron`, and its
/// code spawns two entities, one named by the code (`#coded`).
fn start_game(assets: &Path) -> Game {
    start_game_with(assets, false)
}

/// [`start_game`], read-only if `read_only`.
fn start_game_with(assets: &Path, read_only: bool) -> Game {
    start(assets, read_only, true)
}

/// [`start_game`], whose code no longer spawns the unnamed entity: it was
/// moved into the scene file.
fn start_game_moved(assets: &Path) -> Game {
    start(assets, false, false)
}

fn start(assets: &Path, read_only: bool, spawn_unnamed: bool) -> Game {
    let assets = assets.to_owned();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let flag = Arc::new(AtomicBool::new(false));
        let mut app = App::new();
        app.add_plugins((
            TaskPoolPlugin::default(),
            ScheduleRunnerPlugin::run_loop(Duration::from_millis(2)),
            AssetPlugin {
                file_path: assets.to_string_lossy().into_owned(),
                ..AssetPlugin::default()
            },
            WorldSerializationPlugin,
            if read_only {
                OxeonEditorCompanion::default().read_only()
            } else {
                OxeonEditorCompanion::default()
            }
            .with_port(0)
            .with_token(TOKEN),
        ));
        app.register_type::<Transform>()
            .register_type::<Look>()
            .register_type::<Speed>()
            .register_type::<Rules>()
            .register_type::<Sprite>()
            .init_asset::<Image>()
            .init_resource::<Rules>()
            .insert_resource(Stop(flag.clone()))
            .add_systems(
                Startup,
                |mut commands: Commands, assets: Res<AssetServer>| {
                    commands.spawn(DynamicWorldRoot(assets.load("level.scn.ron")));
                },
            )
            .add_systems(Update, stop);
        let world = app.world_mut();
        world.spawn((Transform::default(), StableId("coded".into())));
        let (ship, drawn) = if spawn_unnamed {
            let image = world.resource::<AssetServer>().load::<Image>("ship.png");
            let ship = world.spawn(Sprite::from_image(image)).id().to_string();
            let image = world.resource_mut::<Assets<Image>>().add(Image::default());
            let drawn = world.spawn(Sprite::from_image(image)).id().to_string();
            (ship, drawn)
        } else {
            Default::default()
        };
        let unnamed = if spawn_unnamed {
            let look = Look {
                size: (1, 2),
                tint: Some(0.25),
                shape: Shape::Square(3),
            };
            world
                .spawn((Transform::default(), look, Marker))
                .id()
                .to_string()
        } else {
            String::new()
        };
        app.finish();
        app.cleanup();
        let addr = app.world().resource::<CompanionAddress>().0;
        tx.send(Game {
            addr,
            stop: flag,
            unnamed,
            ship,
            drawn,
        })
        .unwrap();
        app.run();
    });
    rx.recv_timeout(Duration::from_secs(30)).unwrap()
}

/// A folder of its own with the level in it.
fn level(name: &str) -> (PathBuf, PathBuf) {
    let assets = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("scene-{name}"));
    let _ = std::fs::remove_dir_all(&assets);
    std::fs::create_dir_all(&assets).unwrap();
    let file = assets.join("level.scn.ron");
    std::fs::write(&file, LEVEL).unwrap();
    (assets, file)
}

/// Attaches, names the scene file and waits for the ball to be spawned
/// from it.
fn attach(game: &Game, file: &Path) -> Editor {
    let mut editor = Editor::new();
    editor
        .run_line(&format!(":attach {} {TOKEN}", game.addr))
        .unwrap();
    let session = editor
        .run_line(&format!(":scene \"{}\"", file.display()))
        .unwrap();
    assert_eq!(session["scene"], json!(file.display().to_string()));
    let start = Instant::now();
    loop {
        match editor.run_line("get #ball") {
            Ok(_) => return editor,
            Err(e) if e.code == "no_entity" && start.elapsed() < Duration::from_secs(30) => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(e) => panic!("the ball: {} ({})", e.message, e.code),
        }
    }
}

fn code(result: Result<Value, ApiError>) -> String {
    match result {
        Ok(value) => panic!("expected an error, got {value}"),
        Err(error) => error.code,
    }
}

#[test]
fn a_kept_edit_is_in_the_next_run() {
    let (assets, file) = level("next-run");
    let game = start_game(&assets);
    let mut editor = attach(&game, &file);

    let entry = editor
        .run_line("set #ball Transform.translation.1 100")
        .unwrap();
    assert_eq!(entry["state"], json!("applied"), "{entry}");
    let kept = editor.run_line("keep 1").unwrap();
    assert_eq!(kept["kept"], json!(true), "{kept}");
    let written = std::fs::read_to_string(&file).unwrap();
    // Sorted: resources, then the ball (`ball` < `wall`) and its
    // components by type path; Bevy's own RON for the transform.
    assert_eq!(
        written,
        r#"(
  resources: {
    "scene::Speed": (2.5),
  },
  entities: {
    3: (
      components: {
        "bevy_transform::components::transform::Transform": (
          translation: (0.0, 100.0, 0.0),
          rotation: (0.0, 0.0, 0.0, 1.0),
          scale: (1.0, 1.0, 1.0),
        ),
        "oxeon_editor_companion::StableId": ("ball"),
        "scene::Look": (size: (2, 3), tint: None, shape: Round),
      },
    ),
    7: (
      components: {
        "bevy_transform::components::transform::Transform": (
          translation: (5.0, 0.0, 0.0),
          rotation: (0.0, 0.0, 0.0, 1.0),
          scale: (1.0, 1.0, 1.0),
        ),
        "oxeon_editor_companion::StableId": ("wall"),
      },
    ),
  },
)
"#
    );
    // Kept twice, the same bytes.
    editor.run_line("keep 1").unwrap();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), written);

    // What JSON can't tell apart stays RON's: a tuple, `Some`, a variant.
    editor.run_line("set #ball Look.tint 0.5").unwrap();
    editor
        .run_line("set #ball Look.shape {\"Square\":4}")
        .unwrap();
    editor.run_line("keep 2").unwrap();
    editor.run_line("keep 3").unwrap();
    let written = std::fs::read_to_string(&file).unwrap();
    assert!(
        written.contains(
            "\"scene::Look\": (\n          size: (2, 3),\n          tint: Some(0.5),\n          shape: Square(4),\n        ),"
        ),
        "{written}"
    );
    drop(game);

    // The next run starts with the kept values.
    let game = start_game(&assets);
    let mut editor = attach(&game, &file);
    let ball = editor.run_line("get #ball").unwrap();
    assert_eq!(
        ball["components"][TRANSFORM]["translation"],
        json!([0.0, 100.0, 0.0])
    );
    assert_eq!(
        ball["components"][LOOK],
        json!({ "size": [2, 3], "tint": 0.5, "shape": { "Square": 4 } })
    );
}

/// Only the edited field is kept: a field the game changed live isn't
/// written with it, and an edit reverted, or of an entity the scene file
/// doesn't own, is refused.
#[test]
fn keeps_only_the_edit() {
    let (assets, file) = level("only-the-edit");
    let game = start_game(&assets);
    let mut editor = attach(&game, &file);

    // A live change to x, then an edit of y, kept: x stays as the file has it.
    editor
        .run_line("set #ball Transform.translation.0 9")
        .unwrap();
    editor
        .run_line("set #ball Transform.translation.1 4")
        .unwrap();
    editor.run_line("keep 2").unwrap();
    let written = std::fs::read_to_string(&file).unwrap();
    assert!(
        written.contains("translation: (0.0, 4.0, 0.0),"),
        "{written}"
    );

    editor.run_line("revert 2").unwrap();
    assert_eq!(code(editor.run_line("keep 2")), "reverted");
    assert_eq!(code(editor.run_line("keep 9")), "no_edit");

    // Spawned by the game's code: named, or not.
    editor
        .run_line("set #coded Transform.translation.0 1")
        .unwrap();
    assert_eq!(code(editor.run_line("keep 3")), "not_in_scene");
    editor
        .run_line(&format!("set {} Transform.translation.0 1", game.unnamed))
        .unwrap();
    let error = editor.run_line("keep 4").unwrap_err();
    assert_eq!(error.code, "no_stable_id");
    assert!(error.message.contains("live only"), "{}", error.message);
    // Nothing of these reached the file.
    assert_eq!(std::fs::read_to_string(&file).unwrap(), written);
}

#[test]
fn keeping_needs_a_scene_file() {
    let (assets, file) = level("needs-a-file");
    let game = start_game(&assets);
    let mut editor = attach(&game, &file);
    editor
        .run_line("set #ball Transform.translation.1 2")
        .unwrap();

    // Unnamed, then named but missing, then not a scene.
    let mut fresh = Editor::new();
    fresh
        .run_line(&format!(":attach {} {TOKEN}", game.addr))
        .unwrap();
    fresh
        .run_line("set #ball Transform.translation.1 2")
        .unwrap();
    assert_eq!(code(fresh.run_line("keep 1")), "no_scene");
    let missing = assets.join("missing.scn.ron");
    editor
        .call_json(json!({ "call": "session.scene", "session": 1, "path": missing }))
        .unwrap();
    assert_eq!(code(editor.run_line("keep 1")), "scene_error");
    std::fs::write(&file, "(entities: {").unwrap();
    editor
        .run_line(&format!(":scene \"{}\"", file.display()))
        .unwrap();
    let error = editor.run_line("keep 1").unwrap_err();
    assert_eq!(error.code, "scene_error");
    assert!(error.message.contains("line 1"), "{}", error.message);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "(entities: {");
}

#[test]
fn two_entities_with_one_id_in_the_file() {
    let (assets, file) = level("duplicate-ids");
    let game = start_game(&assets);
    let mut editor = attach(&game, &file);
    editor
        .run_line("set #ball Transform.translation.1 2")
        .unwrap();
    let doubled = LEVEL.replace("\"wall\"", "\"ball\"");
    std::fs::write(&file, &doubled).unwrap();
    let error = editor.run_line("keep 1").unwrap_err();
    assert_eq!(error.code, "scene_error");
    assert!(error.message.contains("two entities"), "{}", error.message);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), doubled);
}

/// A game that stopped answers that it did (`game_error`); the file is
/// left alone. (`lost`, for one that can't be reached, is a unit test of
/// the editor.)
#[test]
fn keeping_after_the_game_stopped() {
    let (assets, file) = level("stopped");
    let game = start_game(&assets);
    let mut editor = attach(&game, &file);
    editor
        .run_line("set #ball Transform.translation.1 2")
        .unwrap();
    drop(game);
    let start = Instant::now();
    loop {
        match editor.run_line("keep 1") {
            Err(e) => {
                assert!(
                    matches!(e.code.as_str(), "game_error" | "lost"),
                    "{}: {}",
                    e.code,
                    e.message
                );
                break;
            }
            Ok(_) => std::fs::write(&file, LEVEL).unwrap(),
        }
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "the game runs on"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(std::fs::read_to_string(&file).unwrap(), LEVEL);
}

#[test]
fn keeping_in_a_read_only_session() {
    let (assets, file) = level("read-only");
    let game = start_game_with(&assets, true);
    let mut editor = attach(&game, &file);
    assert_eq!(
        code(editor.run_line("set #ball Transform.translation.1 2")),
        "read_only"
    );
    // No edit was made, so none can be kept; the file is as it was.
    assert_eq!(code(editor.run_line("keep 1")), "no_edit");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), LEVEL);
}

/// A resource's edit is logged like a component's, reverted and replayed
/// like one, and kept in the file's resources: the next run starts with
/// it, Bevy's loader putting it over the value the game's code inserted.
#[test]
fn a_kept_resource_edit_is_in_the_next_run() {
    let (assets, file) = level("resource");
    let game = start_game(&assets);
    let mut editor = attach(&game, &file);

    assert_eq!(
        editor.run_line("resource Speed").unwrap(),
        json!({ "resource": "scene::Speed", "value": 2.5 })
    );
    let entry = editor.run_line("set_resource Speed 4").unwrap();
    assert_eq!(
        entry,
        json!({
            "n": 1, "kind": "set", "session": 1, "resource": "scene::Speed",
            "old": 2.5, "new": 4, "state": "applied",
        })
    );
    // Replayed (reverted first) and reverted like a component's edit.
    editor.run_line("replay").unwrap();
    assert_eq!(
        editor.run_line("resource Speed").unwrap()["value"],
        json!(2.5)
    );
    let replay = editor.run_line("step").unwrap();
    assert_eq!(replay["current"]["state"], json!("applied"), "{replay}");
    editor.run_line("replay_end").unwrap();
    assert_eq!(
        editor.run_line("resource Speed").unwrap()["value"],
        json!(4.0)
    );
    editor.run_line("revert 1").unwrap();
    assert_eq!(
        editor.run_line("resource Speed").unwrap()["value"],
        json!(2.5)
    );
    assert_eq!(code(editor.run_line("keep 1")), "reverted");
    editor.run_line("set_resource Speed 4").unwrap();
    assert_eq!(
        editor.run_line("resource Speed").unwrap()["value"],
        json!(4.0)
    );

    // A field of a resource the file doesn't have: the game's whole value
    // is written.
    editor.run_line("set_resource Rules.lives 7").unwrap();
    editor.run_line("keep 2").unwrap();
    editor.run_line("keep 3").unwrap();
    let written = std::fs::read_to_string(&file).unwrap();
    assert!(
        written.starts_with(
            r#"(
  resources: {
    "scene::Rules": (
      lives: 7,
      title: "dodge",
    ),
    "scene::Speed": (4.0),
  },
  entities: {
    3: (
"#
        ),
        "{written}"
    );
    drop(game);

    let game = start_game(&assets);
    let mut editor = attach(&game, &file);
    assert_eq!(
        editor.run_line("resource Speed").unwrap()["value"],
        json!(4.0)
    );
    assert_eq!(
        editor.run_line("resource Rules").unwrap()["value"],
        json!({ "lives": 7, "title": "dodge" })
    );
}

#[test]
fn resource_errors() {
    let (assets, file) = level("resource-errors");
    let game = start_game(&assets);
    let mut editor = attach(&game, &file);
    assert_eq!(code(editor.run_line("resource Nope")), "bad_argument");
    let missing = json!({ "call": "world.get_resource", "session": 1, "resource": "scene::Nope" });
    assert_eq!(code(editor.call_json(missing)), "no_resource");
    let set = json!({ "call": "world.set", "session": 1, "resource": "scene::Nope", "value": 1 });
    assert_eq!(code(editor.call_json(set)), "no_resource");
    assert_eq!(
        code(editor.run_line("set_resource Rules.lifes 1")),
        "no_field"
    );
    // Both an entity's component and a resource, or neither.
    let both = json!({
        "call": "world.set", "session": 1, "entity": { "id": "ball" },
        "component": TRANSFORM, "resource": "scene::Speed", "value": 1,
    });
    assert_eq!(code(editor.call_json(both)), "bad_call");
    let neither = json!({ "call": "world.set", "session": 1, "value": 1 });
    assert_eq!(code(editor.call_json(neither)), "bad_call");
    assert!(
        editor
            .run_line("log")
            .unwrap()
            .as_array()
            .unwrap()
            .is_empty()
    );
}

/// Moving an entity the game's code spawns into the scene file: the editor
/// gives it a stable id and writes all its components the game can
/// serialize; the next run, whose code no longer spawns it, loads it from
/// the file.
#[test]
fn a_moved_entity_is_in_the_next_run() {
    let (assets, file) = level("move");
    let game = start_game(&assets);
    let mut editor = attach(&game, &file);

    // An edit before the move: live only, as nothing names the entity.
    editor
        .run_line(&format!("set {} Transform.translation.0 4", game.unnamed))
        .unwrap();
    assert_eq!(code(editor.run_line("keep 1")), "no_stable_id");

    let moved = editor
        .run_line(&format!("move {} crate", game.unnamed))
        .unwrap();
    assert_eq!(moved["id"], json!("crate"), "{moved}");
    assert_eq!(moved["number"], json!(8), "{moved}");
    assert!(moved["left"]["scene::Marker"].is_string(), "{moved}");
    // Computed by Bevy (here when the build registers it for reflection).
    let global = "bevy_transform::components::global_transform::GlobalTransform";
    if let Some(why) = moved["left"].get(global) {
        assert_eq!(why, "Bevy computes it", "{moved}");
    }
    let written = std::fs::read_to_string(&file).unwrap();
    // The file's own entities as they were (but sorted); the moved one
    // after them, under the next free number.
    let expected = r#"(
  resources: {
    "scene::Speed": (2.5),
  },
  entities: {
    3: (
      components: {
        "bevy_transform::components::transform::Transform": (
          translation: (0.0, 1.0, 0.0),
          rotation: (0.0, 0.0, 0.0, 1.0),
          scale: (1.0, 1.0, 1.0),
        ),
        "oxeon_editor_companion::StableId": ("ball"),
        "scene::Look": (size: (2, 3), tint: None, shape: Round),
      },
    ),
    7: (
      components: {
        "bevy_transform::components::transform::Transform": (
          translation: (5.0, 0.0, 0.0),
          rotation: (0.0, 0.0, 0.0, 1.0),
          scale: (1.0, 1.0, 1.0),
        ),
        "oxeon_editor_companion::StableId": ("wall"),
      },
    ),
    8: (
      components: {
MOVED      },
    ),
  },
)
"#;
    let (before, after) = expected.split_once("MOVED").unwrap();
    assert!(
        written.starts_with(before) && written.ends_with(after),
        "{written}"
    );
    let moved_ron = &written[before.len()..written.len() - after.len()];
    assert_eq!(
        moved_ron,
        r#"        "bevy_transform::components::transform::Transform": (
          translation: (4.0, 0.0, 0.0),
          rotation: (0.0, 0.0, 0.0, 1.0),
          scale: (1.0, 1.0, 1.0),
        ),
        "oxeon_editor_companion::StableId": ("crate"),
        "scene::Look": (
          size: (1, 2),
          tint: Some(0.25),
          shape: Square(3),
        ),
"#
    );

    // The entity has its id live too, and the log's earlier edit names it:
    // it can be kept now, and replayed into the next run.
    let live = editor.run_line("get #crate").unwrap();
    assert_eq!(live["entity"].to_string(), {
        let bits = editor.run_line(&format!("get {}", game.unnamed)).unwrap();
        bits["entity"].to_string()
    });
    assert_eq!(editor.run_line("log").unwrap()[0]["id"], json!("crate"));
    editor.run_line("keep 1").unwrap();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), written);
    // Moved once: the file has it now.
    assert_eq!(code(editor.run_line("move #crate")), "in_scene");
    drop(game);

    // The next run, whose code doesn't spawn it, has it from the file.
    let game = start_game_moved(&assets);
    let mut editor = attach(&game, &file);
    let start = Instant::now();
    let moved = loop {
        match editor.run_line("get #crate") {
            Ok(moved) => break moved,
            Err(e) if e.code == "no_entity" && start.elapsed() < Duration::from_secs(30) => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(e) => panic!("the crate: {} ({})", e.message, e.code),
        }
    };
    assert_eq!(
        moved["components"][TRANSFORM]["translation"],
        json!([4.0, 0.0, 0.0])
    );
    assert_eq!(
        moved["components"][LOOK],
        json!({ "size": [1, 2], "tint": 0.25, "shape": { "Square": 3 } })
    );
}

/// What `scene.move` refuses: an entity with no id given, an id another
/// entity has, an entity the file has, a scene file not named, a read-only
/// game. Nothing reaches the file.
#[test]
fn move_errors() {
    let (assets, file) = level("move-errors");
    let game = start_game(&assets);
    let mut editor = attach(&game, &file);
    let unnamed = &game.unnamed;

    assert_eq!(
        code(editor.run_line(&format!("move {unnamed}"))),
        "no_stable_id"
    );
    assert_eq!(
        code(editor.run_line(&format!("move {unnamed} ball"))),
        "ambiguous_id"
    );
    assert_eq!(code(editor.run_line("move #ball")), "in_scene");
    // The code names it: the code's id, or none.
    assert_eq!(code(editor.run_line("move #coded other")), "bad_argument");
    assert_eq!(code(editor.run_line("move 999v0 x")), "no_entity");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), LEVEL);

    let mut fresh = Editor::new();
    fresh
        .run_line(&format!(":attach {} {TOKEN}", game.addr))
        .unwrap();
    assert_eq!(
        code(fresh.run_line(&format!("move {unnamed} crate"))),
        "no_scene"
    );
    // The entity got no id from the refused moves.
    let read = editor.run_line(&format!("get {unnamed}")).unwrap();
    assert!(read.get("id").is_none(), "{read}");

    // Named by the game's code: moved with its own id.
    let moved = editor.run_line("move #coded").unwrap();
    assert_eq!(moved["id"], json!("coded"), "{moved}");
    drop(game);

    let (assets, file) = level("move-read-only");
    let game = start_game_with(&assets, true);
    let mut editor = attach(&game, &file);
    assert_eq!(
        code(editor.run_line(&format!("move {} crate", game.unnamed))),
        "read_only"
    );
    assert_eq!(std::fs::read_to_string(&file).unwrap(), LEVEL);
}

const SPRITE: &str = "bevy_sprite::sprite::Sprite";

/// Waits for the entity with stable id `id` to be spawned from the scene
/// file, and reads it.
fn wait_for(editor: &mut Editor, id: &str) -> Value {
    let start = Instant::now();
    loop {
        match editor.run_line(&format!("get #{id}")) {
            Ok(read) => return read,
            Err(e) if e.code == "no_entity" && start.elapsed() < Duration::from_secs(30) => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(e) => panic!("#{id}: {} ({})", e.message, e.code),
        }
    }
}

/// A value holding an asset handle is kept by the handle's asset path, as
/// Bevy's own scene writer does (`Path("ship.png")`), and the next run's
/// loader loads the image from it. A handle to an image the game made at
/// run time has no path: its component is left out, and says why.
#[test]
fn handles_are_kept_by_their_path() {
    let (assets, file) = level("handles");
    let game = start_game(&assets);
    let mut editor = attach(&game, &file);

    // The editor reads a handle as the reference the file will have.
    let ship = editor.run_line(&format!("get {}", game.ship)).unwrap();
    assert_eq!(
        ship["components"][SPRITE]["image"],
        json!({ "Path": "ship.png" }),
        "{ship}"
    );
    let drawn = editor.run_line(&format!("get {}", game.drawn)).unwrap();
    let why = drawn["skipped"][SPRITE].as_str().unwrap_or_default();
    assert!(why.contains("no asset path"), "{drawn}");

    let moved = editor
        .run_line(&format!("move {} ship", game.ship))
        .unwrap();
    assert!(
        moved["components"]
            .as_array()
            .unwrap()
            .contains(&json!(SPRITE)),
        "{moved}"
    );
    assert!(moved["left"].get(SPRITE).is_none(), "{moved}");
    // An edit of the sprite, kept: the file's handle stays as it was.
    editor.run_line("set #ship Sprite.flip_y true").unwrap();
    editor.run_line("keep 1").unwrap();
    let written = std::fs::read_to_string(&file).unwrap();
    let sprite = written
        .split_once(&format!("\"{SPRITE}\": "))
        .map(|(_, rest)| &rest[..rest.find("\n        ),\n").unwrap() + 10])
        .unwrap_or_else(|| panic!("{written}"));
    assert_eq!(
        sprite,
        r#"(
          image: Path("ship.png"),
          texture_atlas: None,
          color: LinearRgba((
            red: 1.0,
            green: 1.0,
            blue: 1.0,
            alpha: 1.0,
          )),
          flip_x: false,
          flip_y: true,
          custom_size: None,
          rect: None,
          image_mode: Auto,
          alpha_mode: Blend,
        )"#
    );

    // A runtime-made image: the rest of the entity moves, its sprite is
    // left, with the reason.
    let moved = editor
        .run_line(&format!("move {} drawn", game.drawn))
        .unwrap();
    let why = moved["left"][SPRITE].as_str().unwrap_or_default();
    assert!(why.contains("no asset path"), "{moved}");
    // Nothing stands in for the image (Bevy's writer puts the default
    // handle, `Uuid(..)`).
    let written = std::fs::read_to_string(&file).unwrap();
    assert!(!written.contains("Uuid("), "{written}");
    drop(game);

    // The next run loads the sprite from the file, its image from the
    // same path.
    let game = start_game_moved(&assets);
    let mut editor = attach(&game, &file);
    let ship = wait_for(&mut editor, "ship");
    assert_eq!(
        ship["components"][SPRITE]["image"],
        json!({ "Path": "ship.png" }),
        "{ship}"
    );
    assert_eq!(ship["components"][SPRITE]["flip_y"], json!(true), "{ship}");
    let drawn = wait_for(&mut editor, "drawn");
    assert!(drawn["components"].get(SPRITE).is_none(), "{drawn}");
}

/// Keeping and moving write the scene file: a plugin needs `scene` for
/// them, by call and by command, besides `read` (keeping) or `edit`
/// (moving, which gives the entity its stable id in the game).
#[test]
fn keeping_and_moving_need_their_grants() {
    use EditorGrant::{Edit, Read, Scene};
    let (assets, file) = level("grants");
    let game = start_game(&assets);
    let mut editor = attach(&game, &file);
    editor
        .run_line("set #ball Transform.translation.1 100")
        .unwrap();
    let run = |line: &str| json!({ "call": "command.run", "line": line });
    let editing = Plugin::new("editing", [Edit]);
    assert_eq!(
        code(editor.call_json_as(&editing, run("keep 1"))),
        "not_granted"
    );
    let moving = format!("move {} crate", game.unnamed);
    assert_eq!(
        code(editor.call_json_as(&editing, run(&moving))),
        "not_granted"
    );
    let before = std::fs::read_to_string(&file).unwrap();

    let keeper = Plugin::new("keeper", [Read, Scene]);
    let kept = editor
        .call_json_as(&keeper, json!({ "call": "log.keep", "n": 1 }))
        .unwrap();
    assert_eq!(kept["kept"], json!(true), "{kept}");
    let after = std::fs::read_to_string(&file).unwrap();
    assert_ne!(before, after);
    assert!(after.contains("translation: (0.0, 100.0, 0.0)"), "{after}");
    // Moving changes the game: `read` and `scene` aren't enough.
    assert_eq!(
        code(editor.call_json_as(&keeper, run(&moving))),
        "not_granted"
    );
    assert_eq!(std::fs::read_to_string(&file).unwrap(), after);

    let mover = Plugin::new("mover", [Edit, Scene]);
    let bits = entity_bits(&mut editor, &game.unnamed);
    let moved = editor
        .call_json_as(
            &mover,
            json!({ "call": "scene.move", "session": 1, "entity": { "entity": bits }, "id": "crate" }),
        )
        .unwrap();
    assert_eq!(moved["id"], json!("crate"), "{moved}");
    assert!(
        std::fs::read_to_string(&file)
            .unwrap()
            .contains("\"crate\"")
    );
}

fn entity_bits(editor: &mut Editor, shown: &str) -> Value {
    editor.run_line(&format!("get {shown}")).unwrap()["entity"].clone()
}
