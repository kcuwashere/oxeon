//! The `editor` library's typed calls (docs/editor/API.md, "Calls from
//! plugins") against a running game: each builds the message the raw call
//! does, and gives what the raw call gives.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use bevy_app::{App, ScheduleRunnerPlugin, TaskPoolPlugin};
use bevy_ecs::message::{Message, Messages};
use bevy_ecs::prelude::*;
use bevy_reflect::Reflect;
use oxeon::{ModLog, ModReport};
use oxeon_editor::Editor;
use oxeon_editor_companion::{CompanionAddress, OxeonEditorCompanion, StableId};

const TOKEN: &str = "typed-calls-test-token";

#[derive(Component, Reflect)]
#[reflect(Component)]
struct Score(u32);

#[derive(Resource, Reflect)]
#[reflect(Resource)]
struct Rules {
    lives: u32,
}

/// A headless game with the companion, one entity, `#player`, and the
/// resource `Rules`.
fn start_game() -> SocketAddr {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut app = App::new();
        app.add_plugins((
            TaskPoolPlugin::default(),
            ScheduleRunnerPlugin::run_loop(Duration::from_millis(2)),
            OxeonEditorCompanion::default()
                .with_port(0)
                .with_token(TOKEN),
        ));
        app.register_type::<Score>();
        app.register_type::<Rules>();
        app.insert_resource(Rules { lives: 3 });
        app.world_mut().spawn((Score(7), StableId("player".into())));
        app.finish();
        app.cleanup();
        tx.send(app.world().resource::<CompanionAddress>().0)
            .unwrap();
        app.run();
    });
    rx.recv_timeout(Duration::from_secs(30)).unwrap()
}

fn drain<M: Message + Clone>(app: &mut App) -> Vec<M> {
    app.world_mut()
        .resource_mut::<Messages<M>>()
        .drain()
        .collect()
}

/// The plugin: one call a frame, in order, each logged; a call that timed
/// out (a slow game) is made again the next frame.
const PLUGIN: &str = r#"use bevy::prelude::*;

const RULES: &str = "typed_calls::Rules";

#[derive(Resource, Default)]
struct Step {
    i: u32,
    session: u32,
    n: u32,
}

fn tick(mut step: ResMut<Step>) {
    if step.i > 19 {
        return;
    }
    match make(&mut step) {
        Ok(text) => {
            info!("{}", text);
            step.i += 1;
        }
        Err(e) => {
            if e.code != "timed_out" {
                info!("step {}: {} ({})", step.i, e.message, e.code);
                step.i = 100;
            }
        }
    }
}

fn lives(value: &editor::Json) -> String {
    value.get("value").and_then(|v| v.get("lives")).map(|l| l.to_text()).unwrap_or_default()
}

fn at(replay: &editor::Json) -> String {
    replay.get("at").map(|a| a.to_text()).unwrap_or_default()
}

fn state(entry: &editor::Json) -> String {
    entry.get("state").and_then(|s| s.as_str()).unwrap_or("").to_string()
}

fn make(step: &mut Step) -> Result<String, editor::Error> {
    let s = step.session;
    match step.i {
        0 => {
            let session = editor::session::attach("ADDRESS", "TOKEN")?;
            step.session = session.get("id").and_then(|id| id.as_u64()).unwrap_or(0) as u32;
            Ok(format!("attach {} {}", step.session, session.get("state").and_then(|s| s.as_str()).unwrap_or("")))
        }
        1 => {
            let typed = editor::session::timing(s)?;
            let raw = editor::call_text(&format!("{{\"call\":\"session.timing\",\"session\":{}}}", s))?;
            Ok(format!("timing {} {}", typed.get("frames").is_some(), raw.len() == typed.len()))
        }
        2 => {
            let typed = editor::world::get_resource(s, RULES)?;
            let raw = editor::call_text(&format!("{{\"call\":\"world.get_resource\",\"session\":{},\"resource\":\"{}\"}}", s, RULES))?;
            Ok(format!("resource {} {}", lives(&typed), typed.to_text() == raw.to_text()))
        }
        3 | 6 | 8 => {
            let value = editor::Json::Number(format!("{}", step.i + 1));
            let entry = editor::world::set_resource(s, RULES, Some("lives"), value)?;
            step.n = entry.get("n").and_then(|n| n.as_u64()).unwrap_or(0) as u32;
            Ok(format!("set_resource {}", state(&entry)))
        }
        4 => Ok(format!("lives {}", lives(&editor::world::get_resource(s, RULES)?))),
        5 => Ok(format!("revert {}", state(&editor::log::revert(step.n)?))),
        7 => Ok(format!("revert_all {}", editor::log::revert_all()?.len())),
        9 => {
            let replay = editor::log::replay(s)?;
            Ok(format!("replay {} {}", at(&replay), replay.get("edits").map(|e| e.len()).unwrap_or(0)))
        }
        10 => Ok(format!("replay_state {}", at(&editor::log::replay_state()?))),
        11 => Ok(format!("step {}", at(&editor::log::step()?))),
        12 => Ok(format!("back {}", at(&editor::log::back()?))),
        13 => Ok(format!("step {}", at(&editor::log::step()?))),
        14 => Ok(format!("replay_end {}", at(&editor::log::replay_end()?))),
        15 => Ok(format!("replay_state {}", editor::log::replay_state()?.is_null())),
        16 => {
            let session = editor::session::scene(s, "SCENE")?;
            Ok(format!("scene {}", session.get("scene").and_then(|p| p.as_str()) == Some("SCENE")))
        }
        17 => {
            let kept = editor::log::keep(step.n)?;
            Ok(format!("keep {}", kept.get("kept").and_then(|k| k.as_bool()).unwrap_or(false)))
        }
        18 => {
            let rows = editor::world::entities(s)?;
            let rows = rows.get("rows").unwrap();
            let mut player = 0;
            let mut i = 0;
            while i < rows.len() {
                let row = rows.at(i).unwrap();
                if row.get("id").and_then(|id| id.as_str()) == Some("player") {
                    player = row.get("entity").and_then(|e| e.as_u64()).unwrap_or(0);
                }
                i += 1;
            }
            let moved = editor::scene::move_entity(s, player, None)?;
            Ok(format!("move {}", moved.get("id").and_then(|id| id.as_str()).unwrap_or("")))
        }
        _ => {
            editor::session::detach(s)?;
            Ok(format!("detach {}", editor::session::list()?.len()))
        }
    }
}

pub fn plugin(app: &mut App) {
    app.init_resource::<Step>();
    app.add_systems(Update, tick);
}
"#;

/// A plugin granted `full` attaches a game, reads and edits it, replays
/// and keeps its edits and moves an entity into the scene file, with the
/// typed calls alone; the reads give what the raw calls give.
#[test]
fn every_level_0_call_has_a_typed_function() {
    let game = start_game();
    let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("typed-calls");
    let _ = std::fs::remove_dir_all(&root);
    let dir = root.join("typed");
    std::fs::create_dir_all(dir.join("src")).unwrap();
    let scene = root.join("level.scn.ron");
    std::fs::write(&scene, "(\n  resources: {},\n  entities: {},\n)\n").unwrap();
    // A path as a JSON string's text: Windows' backslashes doubled.
    let scene_text = scene.display().to_string().replace('\\', "\\\\");
    std::fs::write(
        dir.join("Oxeon.toml"),
        "[package]\nname = \"typed\"\nversion = \"0.1.0\"\nkind = \"mod\"\n\n[editor]\napi = 0\n\n[sandbox]\neditor = [\"full\"]\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("src/lib.ox"),
        PLUGIN
            .replace("ADDRESS", &game.to_string())
            .replace("TOKEN", TOKEN)
            .replace("SCENE", &scene_text),
    )
    .unwrap();
    let mut editor = Editor::with_config(root.join("config"));
    editor
        .run_line(&format!(":install \"{}\" full", dir.display()))
        .unwrap();

    let mut app = oxeon_editor_app::app(editor);
    app.finish();
    app.cleanup();
    let (mut logs, mut reports) = (Vec::new(), Vec::new());
    // Bounded by time, not frames: a call that times out is retried on the
    // next frame, so a slow machine needs more frames.
    let deadline = std::time::Instant::now() + Duration::from_secs(120);
    while std::time::Instant::now() < deadline {
        app.update();
        logs.extend(drain::<ModLog>(&mut app).into_iter().map(|l| l.text));
        reports.extend(drain::<ModReport>(&mut app));
        if logs.len() >= 20
            || logs
                .iter()
                .any(|l| l.starts_with("step ") && l.contains('('))
        {
            break;
        }
    }
    assert_eq!(
        logs,
        [
            "attach 1 attached",
            "timing true true",
            "resource 3 true",
            "set_resource applied",
            "lives 4",
            "revert reverted",
            "set_resource applied",
            "revert_all 1",
            "set_resource applied",
            "replay 0 1",
            "replay_state 0",
            "step 1",
            "back 0",
            "step 1",
            "replay_end 1",
            "replay_state true",
            "scene true",
            "keep true",
            "move player",
            "detach 0",
        ],
        "{reports:?}"
    );
    let written = std::fs::read_to_string(&scene).unwrap();
    assert!(
        written.contains("\"typed_calls::Rules\": (\n      lives: 9,"),
        "{written}"
    );
    assert!(written.contains("(\"player\")"), "{written}");
}
