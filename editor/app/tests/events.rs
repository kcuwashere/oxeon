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

    /// Runs frames until `done` (at most `max`): for what a plugin's system
    /// makes, which a slow game may make a later frame (its reads wait only
    /// `PLUGIN_TIMEOUT`, then it tries again).
    fn until(&mut self, max: usize, done: impl Fn(&Run) -> bool) {
        for _ in 0..max {
            if done(self) {
                return;
            }
            self.frames(1);
        }
        assert!(done(self), "not done in {max} frames: {:?}", self.reports);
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
    info!("applied {} {}", e.n, e.kind);
}

fn reverted(e: On<EditReverted>) {
    info!("reverted {} {}", e.n, e.kind);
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

/// Sets `#player`'s score once, from a system, when a session is attached:
/// an edit applied by a plugin. Its observer of the attach can't make it
/// (`in_event`).
const WRITER: &str = r#"use bevy::prelude::*;

#[derive(Resource, Default)]
struct Done {
    done: bool,
}

fn attached(e: On<editor::SessionAttached>) {
    match editor::call_text(&set(e.session)) {
        Ok(_) => info!("set in the observer"),
        Err(e) => info!("{}", e.code),
    }
}

fn set(session: u32) -> String {
    format!("{{\"call\":\"world.set\",\"session\":{},\"entity\":{{\"id\":\"player\"}},\"component\":\"events::Score\",\"value\":11}}", session)
}

fn write(mut done: ResMut<Done>) {
    if !done.done && editor::call_text(&set(1)).is_ok() {
        done.done = true;
        info!("set");
    }
}

fn applied(e: On<EditApplied>) {
    info!("heard {}", e.n);
}

pub fn plugin(app: &mut App) {
    app.init_resource::<Done>();
    app.add_systems(Update, write);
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
    // The attach is heard; the writer's edit, made by its system (a frame
    // later if a read of a slow game timed out), is queued for the next
    // frame.
    run.frames(1);
    run.until(500, |run| run.heard("writer").contains(&"set"));
    assert_eq!(run.heard("listener"), ["attached 1"], "{:?}", run.reports);
    assert_eq!(
        run.heard("writer"),
        ["in_event", "set"],
        "{:?}",
        run.reports
    );
    run.frames(1);
    assert_eq!(run.heard("listener"), ["attached 1", "applied 1 set"]);
    assert_eq!(run.heard("writer"), ["in_event", "set", "heard 1"]);

    run.line("set #player events::Score 9");
    run.line("revert 2");
    run.line("detach");
    run.frames(2);
    assert_eq!(
        run.heard("listener"),
        [
            "attached 1",
            "applied 1 set",
            "applied 2 set",
            "reverted 2 set",
            "detached 1"
        ]
    );
    assert_eq!(
        run.heard("writer"),
        ["in_event", "set", "heard 1", "heard 2"]
    );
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
    plugin(
        &mut editor,
        &root,
        "blind_three",
        &[],
        "use bevy::prelude::*;\n\nfn selected(_: On<SelectionChanged>) {\n    info!(\"selected\");\n}\n\npub fn plugin(app: &mut App) {\n    app.add_observer(selected);\n}\n",
    );
    let mut run = Run::start(editor);
    assert_eq!(run.refused.len(), 3, "{:?}", run.refused);
    let refused = |name: &str| {
        run.refused
            .iter()
            .find(|r| r.plugin.as_deref() == Some(name))
            .unwrap_or_else(|| panic!("{name}: {:?}", run.refused))
    };
    for (name, observed) in [
        ("blind_too", "core.edit_applied"),
        ("blind_three", "core.selection_changed"),
    ] {
        let refused = refused(name);
        assert!(
            refused
                .error
                .message
                .contains(&format!("observing `{observed}`")),
            "{refused:?}"
        );
    }
    let refused = refused("blind");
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
    run.line(":select 0v0");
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
        "use bevy::prelude::*;\n\nfn forge(mut commands: Commands) {\n    commands.trigger(EditApplied { n: 99, kind: \"set\".to_string() });\n}\n\npub fn plugin(app: &mut App) {\n    app.add_systems(Update, forge);\n}\n",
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
/// next frames, in order, each once; past the core's bound, the newest
/// edits are dropped, a session's event is kept, and plugins hear first
/// how many were dropped.
#[test]
fn a_flood_is_spread_over_frames_and_bounded() {
    use oxeon_editor::events::MAX_QUEUED_EVENTS;
    use oxeon_editor_app::events::MAX_EVENTS_PER_FRAME;
    let game = start_game();
    let root = folder("flood");
    let mut editor = Editor::with_config(root.join("config"));
    plugin(&mut editor, &root, "listener", &["read"], LISTENER);
    plugin(
        &mut editor,
        &root,
        "dropped",
        &["read"],
        "use bevy::prelude::*;\n\nfn dropped(e: On<EventsDropped>) {\n    info!(\"dropped {}\", e.n);\n}\n\npub fn plugin(app: &mut App) {\n    app.add_observer(dropped);\n}\n",
    );
    let mut run = Run::start(editor);
    run.line(&format!(":attach {game} {TOKEN}"));
    // The attach and the edits, past the bound.
    let edits = MAX_QUEUED_EVENTS + 6;
    for n in 0..edits {
        run.line(&format!("set #player events::Score {n}"));
    }
    run.line("detach");
    run.frames(1);
    assert_eq!(run.heard("dropped"), ["dropped 8"]);
    // `core.events_dropped` first, the attach, then the edits.
    assert_eq!(run.heard("listener").len(), MAX_EVENTS_PER_FRAME - 1);
    run.frames(MAX_QUEUED_EVENTS / MAX_EVENTS_PER_FRAME + 2);
    // Every event kept, in order, each once: the first edits, the newest
    // dropped (7 as they came, 1 for the detach), and the detach.
    let mut expected = vec!["attached 1".to_owned()];
    expected.extend((1..=MAX_QUEUED_EVENTS - 2).map(|n| format!("applied {n} set")));
    expected.push("detached 1".to_owned());
    assert_eq!(run.heard("listener"), expected);
    assert_eq!(run.heard("dropped"), ["dropped 8"]);
}

/// Loops forever (stopped by its fuel) when it hears an edit.
const LOOPER: &str = "use bevy::prelude::*;\n\nfn applied(e: On<EditApplied>) {\n    let mut n = e.n;\n    loop {\n        n = n.wrapping_mul(3).wrapping_add(1);\n        if n == 0 {\n            info!(\"{}\", n);\n        }\n    }\n}\n\npub fn plugin(app: &mut App) {\n    app.add_observer(applied);\n}\n";

/// Panics when it hears an edit.
const TRAPPER: &str = "use bevy::prelude::*;\n\nfn applied(e: On<EditApplied>) {\n    panic!(\"no {}\", e.n);\n}\n\npub fn plugin(app: &mut App) {\n    app.add_observer(applied);\n}\n";

/// A plugin's observer of an event that loops forever or traps fails
/// alone: another plugin's observer of the same event hears every later
/// event, and the editor runs on.
#[test]
fn a_failing_observer_stops_no_other() {
    let game = start_game();
    let root = folder("failing");
    let mut editor = Editor::with_config(root.join("config"));
    plugin(&mut editor, &root, "looper", &["read"], LOOPER);
    plugin(&mut editor, &root, "trapper", &["read"], TRAPPER);
    plugin(&mut editor, &root, "listener", &["read"], LISTENER);
    let mut run = Run::start(editor);
    assert!(run.refused.is_empty(), "{:?}", run.refused);
    run.line(&format!(":attach {game} {TOKEN}"));
    let mut expected = vec!["attached 1".to_owned()];
    for n in 1..=3 {
        run.line(&format!("set #player events::Score {n}"));
        run.frames(1);
        expected.push(format!("applied {n} set"));
    }
    run.line("revert 3");
    run.frames(2);
    expected.push("reverted 3 set".to_owned());
    assert_eq!(run.heard("listener"), expected, "{:?}", run.reports);
    let failed = |name: &str| {
        run.reports
            .iter()
            .any(|r| matches!(r, ModReport::Failed(f) if f.name == name))
    };
    assert!(failed("looper"), "{:?}", run.reports);
    assert!(failed("trapper"), "{:?}", run.reports);
    assert!(!failed("listener"), "{:?}", run.reports);
    // The editor runs on: the user's calls answer.
    assert_eq!(run.line("log").as_array().map(Vec::len), Some(3));
}

/// Writes `#player`'s score each time it hears an edit: with another one,
/// they'd answer each other's edits forever. The core refuses the write
/// (`in_event`), so the user's one edit stays the only one.
fn echo(value: u32) -> String {
    r#"use bevy::prelude::*;

fn applied(e: On<EditApplied>) {
    let request = "{\"call\":\"world.set\",\"session\":1,\"entity\":{\"id\":\"player\"},\"component\":\"events::Score\",\"value\":VALUE}";
    match editor::call_text(request) {
        Ok(_) => info!("set after {}", e.n),
        Err(error) => info!("{}", error.code),
    }
}

pub fn plugin(app: &mut App) {
    app.add_observer(applied);
}
"#
    .replace("VALUE", &value.to_string())
}

/// Observers that edit on each edit (one alone, or two feeding each other)
/// are refused the edit: one edit by the user stays one.
#[test]
fn observers_cannot_feed_each_other_edits() {
    let game = start_game();
    let root = folder("echo");
    let mut editor = Editor::with_config(root.join("config"));
    plugin(&mut editor, &root, "ping", &["read", "edit"], &echo(1));
    plugin(&mut editor, &root, "pong", &["read", "edit"], &echo(2));
    let mut run = Run::start(editor);
    assert!(run.refused.is_empty(), "{:?}", run.refused);
    run.line(&format!(":attach {game} {TOKEN}"));
    run.line("set #player events::Score 9");
    run.frames(5);
    assert_eq!(run.heard("ping"), ["in_event"], "{:?}", run.reports);
    assert_eq!(run.heard("pong"), ["in_event"]);
    let log = run.line("log");
    assert_eq!(log.as_array().map(Vec::len), Some(1), "{log}");
    assert_eq!(
        run.line("get #player events::Score")["components"]["events::Score"],
        serde_json::json!(9)
    );
}

/// A plugin's own event named as one of the core's is its own, as in
/// Rust: in a module (`mine::EditApplied`) or at its root, where it
/// shadows the editor's. It loads, granted `read` or not, and its
/// observer hears its own triggers (`n` 5 or 7), never the core's (`n` 1).
#[test]
fn a_plugins_own_event_named_as_the_cores_is_its_own() {
    let game = start_game();
    let root = folder("own");
    let mut editor = Editor::with_config(root.join("config"));
    plugin(&mut editor, &root, "listener", &["read"], LISTENER);
    let own = r#"use bevy::prelude::*;

mod mine {
    #[derive(Event)]
    pub struct EditApplied {
        pub n: u32,
    }
}

fn ping(mut commands: Commands) {
    commands.trigger(mine::EditApplied { n: 5 });
}

fn heard(e: On<mine::EditApplied>) {
    info!("own {}", e.n);
}

pub fn plugin(app: &mut App) {
    app.add_systems(Update, ping);
    app.add_observer(heard);
}
"#;
    let at_root = r#"use bevy::prelude::*;

#[derive(Event)]
pub struct EditApplied {
    pub n: u32,
}

fn ping(mut commands: Commands) {
    commands.trigger(EditApplied { n: 7 });
}

fn heard(e: On<EditApplied>) {
    info!("own {}", e.n);
}

pub fn plugin(app: &mut App) {
    app.add_systems(Update, ping);
    app.add_observer(heard);
}
"#;
    let plugins = [
        ("own", own, "own 5"),
        ("own_read", own, "own 5"),
        ("at_root", at_root, "own 7"),
        ("at_root_read", at_root, "own 7"),
    ];
    for (name, source, _) in plugins {
        let grants: &[&str] = if name.ends_with("_read") {
            &["read"]
        } else {
            &[]
        };
        plugin(&mut editor, &root, name, grants, source);
    }
    let mut run = Run::start(editor);
    assert!(run.refused.is_empty(), "{:?}", run.refused);
    run.line(&format!(":attach {game} {TOKEN}"));
    run.line("set #player events::Score 9");
    run.frames(2);
    // The core's observer never hears the plugins' own triggers (5, 7).
    assert_eq!(run.heard("listener"), ["attached 1", "applied 1 set"]);
    for (name, _, own) in plugins {
        let heard = run.heard(name);
        assert!(!heard.is_empty(), "{name}: {:?}", run.reports);
        assert!(heard.iter().all(|h| *h == own), "{name}: {heard:?}");
    }
}
