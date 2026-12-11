//! The core's events for plugins' observers (docs/EDITOR.md, "Events"):
//! queued by the core during a call, triggered once per frame in the
//! editor's world, heard by observers of plugins granted `read`.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use bevy_app::{App, ScheduleRunnerPlugin, TaskPoolPlugin};
use bevy_ecs::message::{Message, Messages};
use bevy_ecs::prelude::*;
use bevy_reflect::Reflect;
use oxeon::{ModLog, ModReport};
use oxeon_editor::Editor;
use oxeon_editor_app::{Core, PluginRefused};
use oxeon_editor_companion::{CompanionAddress, OxeonEditorCompanion, StableId};

const TOKEN: &str = "events-test-token-42";

#[derive(Component, Reflect)]
#[reflect(Component)]
struct Score(u32);

/// A headless game with the companion and one entity, `#player`.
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
        app.world_mut().spawn((Score(7), StableId("player".into())));
        app.finish();
        app.cleanup();
        tx.send(app.world().resource::<CompanionAddress>().0)
            .unwrap();
        app.run();
    });
    rx.recv_timeout(Duration::from_secs(30)).unwrap()
}

fn folder(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("events-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Writes plugin `name` into `root/name`, asking for `grants` (and
/// approved them), with `lib` as its `src/lib.ox`, and installs it.
fn plugin(editor: &mut Editor, root: &Path, name: &str, grants: &[&str], lib: &str) {
    let dir = root.join(name);
    std::fs::create_dir_all(dir.join("src")).unwrap();
    let asked = grants
        .iter()
        .map(|g| format!("\"{g}\""))
        .collect::<Vec<_>>()
        .join(", ");
    std::fs::write(
        dir.join("Oxeon.toml"),
        format!(
            "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nkind = \"mod\"\n\n[editor]\napi = 0\n\n[sandbox]\neditor = [{asked}]\n"
        ),
    )
    .unwrap();
    std::fs::write(dir.join("src/lib.ox"), lib).unwrap();
    editor
        .run_line(&format!(
            ":install \"{}\" {}",
            dir.display(),
            grants.join(" ")
        ))
        .unwrap();
}

fn drain<M: Message + Clone>(app: &mut App) -> Vec<M> {
    app.world_mut()
        .resource_mut::<Messages<M>>()
        .drain()
        .collect()
}

/// What the plugins logged, as `(plugin, text)`, and the reports, in
/// `frames` frames.
struct Run {
    app: App,
    logs: Vec<(String, String)>,
    reports: Vec<ModReport>,
    refused: Vec<PluginRefused>,
}

impl Run {
    fn start(editor: Editor) -> Run {
        let mut app = oxeon_editor_app::app(editor);
        app.finish();
        app.cleanup();
        let mut run = Run {
            app,
            logs: Vec::new(),
            reports: Vec::new(),
            refused: Vec::new(),
        };
        // The plugins load in the first frames.
        run.frames(4);
        run
    }

    fn frames(&mut self, n: usize) {
        for _ in 0..n {
            self.app.update();
            let logs = drain::<ModLog>(&mut self.app);
            self.logs
                .extend(logs.into_iter().map(|log| (log.name, log.text)));
            self.reports.extend(drain::<ModReport>(&mut self.app));
            self.refused.extend(drain::<PluginRefused>(&mut self.app));
        }
    }

    /// Runs `line` as the user.
    fn line(&mut self, line: &str) -> serde_json::Value {
        self.app
            .world_mut()
            .resource_mut::<Core>()
            .editor
            .run_line(line)
            .unwrap()
    }

    fn heard(&self, name: &str) -> Vec<&str> {
        self.logs
            .iter()
            .filter(|(n, _)| n == name)
            .map(|(_, t)| t.as_str())
            .collect()
    }
}

const LISTENER: &str = r#"use bevy::prelude::*;

fn attached(e: On<SessionAttached>) {
    info!("attached {}", e.session);
}

fn applied(e: On<editor::EditApplied>) {
    info!("applied {}", e.n);
}

fn reverted(e: On<EditReverted>) {
    info!("reverted {}", e.n);
}

fn detached(e: On<SessionDetached>) {
    info!("detached {}", e.session);
}

pub fn plugin(app: &mut App) {
    app.add_observer(attached);
    app.add_observer(applied);
    app.add_observer(reverted);
    app.add_observer(detached);
}
"#;

/// Sets `#player`'s score when a session is attached: an edit applied by
/// a plugin, from its observer.
const WRITER: &str = r#"use bevy::prelude::*;

fn attached(e: On<editor::SessionAttached>) {
    let request = format!("{{\"call\":\"world.set\",\"session\":{},\"entity\":{{\"id\":\"player\"}},\"component\":\"events::Score\",\"value\":11}}", e.session);
    match editor::call_text(&request) {
        Ok(_) => info!("set"),
        Err(e) => info!("{}", e.code),
    }
}

fn applied(e: On<EditApplied>) {
    info!("heard {}", e.n);
}

pub fn plugin(app: &mut App) {
    app.add_observer(attached);
    app.add_observer(applied);
}
"#;

/// A plugin's observer hears the edits applied by the user and by another
/// plugin, and reverted, once each, in order, a frame after the call that
/// made them; a plugin that made the edit hears it too, as every plugin
/// does.
#[test]
fn observers_hear_edits_by_the_user_and_by_plugins() {
    let game = start_game();
    let root = folder("hear");
    let mut editor = Editor::with_config(root.join("config"));
    plugin(&mut editor, &root, "listener", &["read"], LISTENER);
    plugin(&mut editor, &root, "writer", &["edit"], WRITER);
    let mut run = Run::start(editor);
    assert!(run.refused.is_empty(), "{:?}", run.refused);

    run.line(&format!(":attach {game} {TOKEN}"));
    // The attach is heard; the writer's edit, made in its observer, is
    // queued for the next frame.
    run.frames(1);
    assert_eq!(run.heard("listener"), ["attached 1"], "{:?}", run.reports);
    assert_eq!(run.heard("writer"), ["set"], "{:?}", run.reports);
    run.frames(1);
    assert_eq!(run.heard("listener"), ["attached 1", "applied 1"]);
    assert_eq!(run.heard("writer"), ["set", "heard 1"]);

    run.line("set #player events::Score 9");
    run.line("revert 2");
    run.line("detach");
    run.frames(2);
    assert_eq!(
        run.heard("listener"),
        [
            "attached 1",
            "applied 1",
            "applied 2",
            "reverted 2",
            "detached 1"
        ]
    );
    assert_eq!(run.heard("writer"), ["set", "heard 1", "heard 2"]);
    assert!(
        !run.reports
            .iter()
            .any(|r| matches!(r, ModReport::Failed(_))),
        "{:?}",
        run.reports
    );
}

/// Observing a core event needs `read`: a plugin without it is refused
/// when it loads (`not_granted`), and hears nothing.
#[test]
fn observing_without_read_is_refused() {
    let game = start_game();
    let root = folder("blind");
    let mut editor = Editor::with_config(root.join("config"));
    plugin(&mut editor, &root, "blind", &[], LISTENER);
    plugin(
        &mut editor,
        &root,
        "blind_too",
        &["sessions"],
        "use bevy::prelude::*;\n\nfn applied(e: On<editor::EditApplied>) {\n    info!(\"applied {}\", e.n);\n}\n\npub fn plugin(app: &mut App) {\n    app.add_observer(applied);\n}\n",
    );
    let mut run = Run::start(editor);
    assert_eq!(run.refused.len(), 2, "{:?}", run.refused);
    assert_eq!(run.refused[1].plugin.as_deref(), Some("blind_too"));
    assert!(
        run.refused[1]
            .error
            .message
            .contains("observing `core.edit_applied`"),
        "{:?}",
        run.refused[1]
    );
    let refused = &run.refused[0];
    assert_eq!(refused.plugin.as_deref(), Some("blind"));
    assert_eq!(refused.error.code, "not_granted");
    assert!(
        refused
            .error
            .message
            .contains("isn't granted `read`, which observing `core.session_attached` needs"),
        "{}",
        refused.error.message
    );
    run.line(&format!(":attach {game} {TOKEN}"));
    run.frames(2);
    assert!(run.logs.is_empty(), "{:?}", run.logs);
}

/// A plugin can't trigger the core's events: no plugin makes another hear
/// an edit that wasn't made.
#[test]
fn plugins_cannot_trigger_core_events() {
    let root = folder("forge");
    let mut editor = Editor::with_config(root.join("config"));
    plugin(&mut editor, &root, "listener", &["read"], LISTENER);
    plugin(
        &mut editor,
        &root,
        "forger",
        &["read"],
        "use bevy::prelude::*;\n\nfn forge(mut commands: Commands) {\n    commands.trigger(EditApplied { n: 99 });\n}\n\npub fn plugin(app: &mut App) {\n    app.add_systems(Update, forge);\n}\n",
    );
    let mut run = Run::start(editor);
    run.frames(2);
    assert!(run.heard("listener").is_empty(), "{:?}", run.logs);
    let failed = run
        .reports
        .iter()
        .filter_map(|r| match r {
            ModReport::Failed(f) => Some(f),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert!(
        failed.iter().any(|f| f.name == "forger"
            && f.error
                .contains("`EditApplied` is triggered only by the host")),
        "{:?}",
        run.reports
    );
}

/// A flood of events (more than a frame delivers) is delivered over the
/// next frames, in order, each once; past the core's bound, the newest are
/// dropped and counted rather than kept.
#[test]
fn a_flood_is_spread_over_frames_and_bounded() {
    use oxeon_editor::events::MAX_QUEUED_EVENTS;
    use oxeon_editor_app::events::MAX_EVENTS_PER_FRAME;
    let game = start_game();
    let root = folder("flood");
    let mut editor = Editor::with_config(root.join("config"));
    plugin(
        &mut editor,
        &root,
        "counter",
        &["read"],
        "use bevy::prelude::*;\n\nfn attached(e: On<SessionAttached>) {\n    info!(\"{}\", e.session);\n}\n\npub fn plugin(app: &mut App) {\n    app.add_observer(attached);\n}\n",
    );
    let mut run = Run::start(editor);
    // Attaching and detaching, past the bound.
    let total = MAX_QUEUED_EVENTS + 6;
    for _ in 0..total / 2 {
        run.line(&format!(":attach {game} {TOKEN}"));
        run.line("detach");
    }
    run.frames(1);
    assert_eq!(run.heard("counter").len(), MAX_EVENTS_PER_FRAME / 2);
    run.frames(MAX_QUEUED_EVENTS / MAX_EVENTS_PER_FRAME + 2);
    let heard = run.heard("counter");
    // Every attach queued, in order, each once: the bound's half (as
    // detaches are the other half), and none of the dropped.
    let expected = (1..=MAX_QUEUED_EVENTS / 2)
        .map(|n| n.to_string())
        .collect::<Vec<_>>();
    assert_eq!(heard, expected);
}
