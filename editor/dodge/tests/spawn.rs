//! `world.spawn` from a plugin against dodge: the plugin spawns an entity
//! with a `Transform` through the `editor` library, the edit log panel
//! (`editor/examples/edit_log`) shows the spawn, `world.get` reads the
//! entity, and reverting the spawn despawns it.

mod common;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde_json::json;

use common::{Run, attach, example, first, free_port, start_dodge};

/// The test plugin: once a game is attached, one `world.spawn` (from a
/// system, as a plugin edits), logged with the entity; the edit log's
/// events logged with their kind.
const SPAWNER: &str = r#"use bevy::prelude::*;

const COMPONENTS: &str = "{\"bevy_transform::components::transform::Transform\": {\"translation\": [12.0, 34.0, 0.0], \"rotation\": [0.0, 0.0, 0.0, 1.0], \"scale\": [1.0, 1.0, 1.0]}}";

#[derive(Resource, Default)]
struct Done(bool);

fn spawn_once(mut done: ResMut<Done>) {
    if done.0 {
        return;
    }
    let Ok(sessions) = editor::session::list() else {
        return;
    };
    let Some(session) = sessions.at(0) else {
        return;
    };
    let id = session.get("id").and_then(|id| id.as_u64()).unwrap_or(0) as u32;
    let Ok(components) = editor::json::parse(COMPONENTS) else {
        info!("bad components");
        done.0 = true;
        return;
    };
    done.0 = true;
    match editor::world::spawn(id, components) {
        Ok(entity) => info!("spawned {}", entity),
        Err(e) => info!("refused {}: {}", e.code, e.message),
    }
}

fn applied(e: On<EditApplied>) {
    info!("applied {} {}", e.n, e.kind);
}

fn reverted(e: On<EditReverted>) {
    info!("reverted {} {}", e.n, e.kind);
}

pub fn plugin(app: &mut App) {
    app.init_resource::<Done>();
    app.add_systems(Update, spawn_once);
    app.add_observer(applied);
    app.add_observer(reverted);
}
"#;

/// The spawner's folder, written under the tests' own folder.
fn spawner() -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("spawner-plugin");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(
        dir.join("Oxeon.toml"),
        "[package]\nname = \"spawner\"\nversion = \"0.1.0\"\nkind = \"mod\"\n\n[editor]\napi = 0\n\n[sandbox]\neditor = [\"edit\"]\n",
    )
    .unwrap();
    std::fs::write(dir.join("src/lib.ox"), SPAWNER).unwrap();
    dir
}

impl Run {
    /// Waits (by the clock) for a plugin's log line starting with `start`.
    fn logged(&mut self, start: &str) -> String {
        let deadline = Instant::now() + Duration::from_secs(30);
        while Instant::now() < deadline {
            if let Some(line) = self.logs.iter().find(|l| l.starts_with(start)) {
                return line.clone();
            }
            self.frames(1);
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("not logged: {start}: {:?} {:?}", self.logs, self.reports);
    }
}

#[test]
fn a_plugin_spawns_an_entity_and_the_log_despawns_it() {
    let port = free_port();
    let _game = start_dodge(port);
    let mut run = Run::start(
        "spawn",
        &[(example("edit_log"), "read"), (spawner(), "edit")],
    );
    assert!(run.refused.is_empty(), "{:?}", run.refused);
    attach(&mut run.editor().editor, port);

    let spawned = run.logged("spawned ");
    let bits: u64 = spawned["spawned ".len()..].parse().unwrap();
    let read = run
        .editor()
        .editor
        .call_json(json!({ "call": "world.get", "session": 1, "entity": { "entity": bits } }))
        .unwrap();
    assert_eq!(
        read["components"]["bevy_transform::components::transform::Transform"]["translation"],
        json!([12.0, 34.0, 0.0]),
        "{read}"
    );
    run.logged("applied 1 spawn");
    let line = format!("1 applied spawned entity {bits}");
    let lines = run.log_lines_once(|l| l.iter().any(|(text, _)| *text == line));
    assert!(first(&lines, "1 edit"), "{lines:?}");

    run.line("revert 1");
    let gone = run
        .editor()
        .editor
        .call_json(json!({ "call": "world.get", "session": 1, "entity": { "entity": bits } }))
        .unwrap_err();
    assert_eq!(gone.code, "no_entity", "{gone:?}");
    run.logged("reverted 1 spawn");
    let line = format!("1 reverted spawned entity {bits}");
    run.log_lines_once(|l| l.iter().any(|(text, _)| *text == line));
    run.assert_ran();
}
