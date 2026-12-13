//! Reloading plugins as their files change (docs/EDITOR.md, "Running in
//! the editor"): a folder plugin changed on disk is checked again, built,
//! and swapped in; its old panels and commands go first. A version refused
//! or not compiling leaves the old one running.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use bevy_app::App;
use bevy_ecs::message::{Message, Messages};
use oxeon::{ModLog, ModReport};
use oxeon_editor::{ApiError, Editor};
use oxeon_editor_app::{Core, LoadedPlugins, PluginRefused};
use serde_json::{Value, json};

fn folder(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("reload-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn manifest(dir: &Path, grants: &str) {
    let name = dir.file_name().unwrap().to_str().unwrap();
    std::fs::write(
        dir.join("Oxeon.toml"),
        format!(
            "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nkind = \"mod\"\n\n[editor]\napi = 0\n\n[sandbox]\neditor = [{grants}]\n"
        ),
    )
    .unwrap();
}

/// Version `version` of a plugin: at `Startup` it registers `kept` (which
/// replies with the version) and each of `commands` (each replying with
/// its name), and opens the panel `main`.
fn plugin_source(version: &str, commands: &[&str]) -> String {
    let mut register = String::new();
    let mut handlers = String::new();
    for name in commands {
        register.push_str(&format!(
            "    info!(\"{name} {{}}\", command::register(\"{name}\", \"A command.\", Vec::new(), \"{name}\").is_ok());\n"
        ));
        handlers.push_str(&format!(
            "pub fn {name}() {{\n    command::reply(Json::Str(\"{name}\".to_string())).unwrap();\n}}\n\n"
        ));
    }
    format!(
        "use bevy::prelude::*;\nuse editor::Json;\nuse editor::command;\n\nfn start() {{\n    info!(\"kept {{}}\", command::register(\"kept\", \"Its version.\", Vec::new(), \"kept\").is_ok());\n{register}    info!(\"panel {{}}\", editor::ui::panel(\"main\", \"Main\", \"left\").is_ok());\n    info!(\"started {version}\");\n}}\n\npub fn kept() {{\n    command::reply(Json::Str(\"{version}\".to_string())).unwrap();\n}}\n\n{handlers}pub fn plugin(app: &mut App) {{\n    app.add_systems(Startup, start);\n}}\n"
    )
}

/// The plugin `name` in `root`, installed with `read`.
fn install(editor: &mut Editor, root: &Path, name: &str, lib: &str) -> PathBuf {
    let dir = root.join(name);
    std::fs::create_dir_all(dir.join("src")).unwrap();
    manifest(&dir, "\"read\"");
    std::fs::write(dir.join("src/lib.ox"), lib).unwrap();
    editor
        .run_line(&format!(":install \"{}\" read", dir.display()))
        .unwrap();
    dir
}

#[derive(Default, Debug)]
struct Seen {
    refused: Vec<PluginRefused>,
    reports: Vec<ModReport>,
    logs: Vec<String>,
}

struct Run {
    app: App,
    seen: Seen,
}

impl Run {
    fn start(editor: Editor) -> Run {
        let mut app = oxeon_editor_app::app(editor);
        app.finish();
        app.cleanup();
        let mut run = Run {
            app,
            seen: Seen::default(),
        };
        run.frames(3);
        run
    }

    fn frame(&mut self) {
        self.app.update();
        self.seen
            .refused
            .extend(drain::<PluginRefused>(&mut self.app));
        self.seen.reports.extend(drain::<ModReport>(&mut self.app));
        self.seen.logs.extend(
            drain::<ModLog>(&mut self.app)
                .into_iter()
                .map(|log| log.text),
        );
    }

    fn frames(&mut self, n: usize) {
        for _ in 0..n {
            self.frame();
        }
    }

    /// Frames until `done`, at most 60 s (a reload is seen within
    /// `WATCH_EVERY`, then built on a thread).
    fn until(&mut self, what: &str, mut done: impl FnMut(&mut Run) -> bool) {
        let start = Instant::now();
        while !done(self) {
            assert!(
                start.elapsed() < Duration::from_secs(60),
                "never {what}: {:?}",
                self.seen
            );
            std::thread::sleep(Duration::from_millis(10));
            self.frame();
        }
    }

    fn line(&mut self, line: &str) -> Result<Value, ApiError> {
        self.app
            .world_mut()
            .resource_mut::<Core>()
            .editor
            .run_line(line)
    }

    fn panels(&self) -> Vec<(String, u64)> {
        self.app
            .world()
            .resource::<Core>()
            .editor
            .panels()
            .into_iter()
            .map(|p| (p.name, p.entity))
            .collect()
    }

    fn logged(&self, text: &str) -> usize {
        self.seen.logs.iter().filter(|t| *t == text).count()
    }
}

fn drain<M: Message + Clone>(app: &mut App) -> Vec<M> {
    app.world_mut()
        .resource_mut::<Messages<M>>()
        .drain()
        .collect()
}

/// A change to a plugin's source reloads it: its old panel goes and its
/// new version opens it again, its commands are the new version's (one it
/// no longer registers is gone, a new one is there), and its handlers run
/// in the new version.
#[test]
fn a_changed_plugin_is_reloaded_its_commands_and_panels_replaced() {
    let root = folder("changed");
    let mut editor = Editor::with_config(root.join("config"));
    let dir = install(
        &mut editor,
        &root,
        "reloader",
        &plugin_source("v1", &["old"]),
    );

    let mut run = Run::start(editor);
    assert_eq!(run.logged("started v1"), 1, "{:?}", run.seen);
    assert_eq!(run.line(":kept"), Ok(json!("v1")));
    assert_eq!(run.line(":old"), Ok(json!("old")));
    let before = run.panels();
    assert_eq!(before.len(), 1, "{before:?}");
    assert_eq!(before[0].0, "reloader.main");

    std::fs::write(
        dir.join("src/lib.ox"),
        plugin_source("v2", &["new", "newer"]),
    )
    .unwrap();
    run.until("reloaded", |run| run.logged("started v2") == 1);
    assert_eq!(run.logged("kept true"), 2, "{:?}", run.seen);
    assert_eq!(run.logged("panel true"), 2, "{:?}", run.seen);
    assert!(run.seen.refused.is_empty(), "{:?}", run.seen);
    assert_eq!(run.line(":kept"), Ok(json!("v2")));
    assert_eq!(run.line(":new"), Ok(json!("new")));
    assert_eq!(run.line(":old").unwrap_err().code, "unknown_command");
    let after = run.panels();
    assert_eq!(after.len(), 1, "{after:?}");
    assert_eq!(after[0].0, "reloader.main");
    assert_ne!(after[0].1, before[0].1, "a new panel, with a new node");
    run.frame();
    let old = bevy_ecs::entity::Entity::from_bits(before[0].1);
    assert!(
        run.app.world().get_entity(old).is_err(),
        "the old panel's node is gone"
    );
    let new = bevy_ecs::entity::Entity::from_bits(after[0].1);
    assert!(run.app.world().get_entity(new).is_ok());
}

/// A new version asking for a grant the user didn't approve is refused,
/// as at start (`grants_grew`), and the old version runs on with its
/// panels and commands; one that doesn't compile is reported, the old
/// version kept, until it's fixed.
#[test]
fn a_refused_or_broken_version_leaves_the_old_one_running() {
    let root = folder("refused");
    let mut editor = Editor::with_config(root.join("config"));
    let dir = install(&mut editor, &root, "steady", &plugin_source("v1", &[]));
    let mut run = Run::start(editor);
    assert_eq!(run.line(":kept"), Ok(json!("v1")));
    let panels = run.panels();

    manifest(&dir, "\"read\", \"edit\"");
    std::fs::write(dir.join("src/lib.ox"), plugin_source("v2", &[])).unwrap();
    run.until("refused", |run| !run.seen.refused.is_empty());
    let refused = &run.seen.refused[0];
    assert_eq!(refused.plugin.as_deref(), Some("steady"));
    assert_eq!(refused.error.code, "grants_grew", "{refused:?}");
    run.frames(3);
    assert_eq!(run.line(":kept"), Ok(json!("v1")));
    assert_eq!(run.panels(), panels);
    assert_eq!(run.logged("started v2"), 0);

    manifest(&dir, "\"read\"");
    std::fs::write(
        dir.join("src/lib.ox"),
        "pub fn plugin(app: &mut App) {\n    oops\n}\n",
    )
    .unwrap();
    run.until("reported", |run| {
        run.seen
            .reports
            .iter()
            .any(|r| matches!(r, ModReport::CompileFailed { .. }))
    });
    let failed = run
        .seen
        .reports
        .iter()
        .find_map(|r| match r {
            ModReport::CompileFailed {
                name,
                kept_previous,
                ..
            } => Some((name.clone(), *kept_previous)),
            _ => None,
        })
        .unwrap();
    assert_eq!(failed, ("steady".to_owned(), true));
    run.frames(3);
    assert_eq!(run.line(":kept"), Ok(json!("v1")));
    assert_eq!(run.panels(), panels);

    std::fs::write(dir.join("src/lib.ox"), plugin_source("v3", &[])).unwrap();
    run.until("fixed", |run| run.logged("started v3") == 1);
    assert_eq!(run.line(":kept"), Ok(json!("v3")));
}

/// A plugin that didn't compile at start loads once it's fixed.
#[test]
fn a_plugin_broken_at_start_loads_once_fixed() {
    let root = folder("fixed");
    let mut editor = Editor::with_config(root.join("config"));
    let dir = install(
        &mut editor,
        &root,
        "later",
        "pub fn plugin(app: &mut App) {\n    oops\n}\n",
    );
    let mut run = Run::start(editor);
    assert!(
        run.seen.reports.iter().any(|r| matches!(
            r,
            ModReport::CompileFailed {
                kept_previous: false,
                ..
            }
        )),
        "{:?}",
        run.seen
    );
    assert!(run.app.world().resource::<LoadedPlugins>().0.is_empty());

    std::fs::write(dir.join("src/lib.ox"), plugin_source("v1", &[])).unwrap();
    run.until("loaded", |run| run.logged("started v1") == 1);
    assert_eq!(run.line(":kept"), Ok(json!("v1")));
    let loaded = &run.app.world().resource::<LoadedPlugins>().0;
    assert_eq!(
        loaded.iter().map(|p| p.name()).collect::<Vec<_>>(),
        ["later"]
    );
}

/// A plugin that makes a `sessions` call every frame, logging its answer's
/// code as `version`.
fn caller_source(version: &str) -> String {
    r#"use bevy::prelude::*;

fn tick() {
    match editor::call_text("{\"call\":\"session.detach\",\"session\":1}") {
        Ok(_) => info!("VERSION ok"),
        Err(e) => info!("VERSION {}", e.code),
    }
}

fn start() {
    info!("started VERSION");
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, start);
    app.add_systems(Update, tick);
}
"#
    .replace("VERSION", version)
}

/// A new version asking for fewer grants gets them only once it's swapped
/// in: the old version runs with its own grants to its end.
#[test]
fn a_new_versions_grants_wait_for_it_to_run() {
    let root = folder("grants");
    let mut editor = Editor::with_config(root.join("config"));
    let dir = root.join("shrinking");
    std::fs::create_dir_all(dir.join("src")).unwrap();
    manifest(&dir, "\"read\", \"sessions\"");
    std::fs::write(dir.join("src/lib.ox"), caller_source("v1")).unwrap();
    editor
        .run_line(&format!(":install \"{}\" read sessions", dir.display()))
        .unwrap();
    let mut run = Run::start(editor);
    let sessions = |run: &Run| {
        run.app
            .world()
            .resource::<Core>()
            .running("shrinking")
            .map(|p| p.has(oxeon_editor::EditorGrant::Sessions))
    };
    assert_eq!(sessions(&run), Some(true), "{:?}", run.seen);

    manifest(&dir, "\"read\"");
    std::fs::write(dir.join("src/lib.ox"), caller_source("v2")).unwrap();
    run.until("reloaded", |run| {
        if sessions(run) == Some(false) {
            assert_eq!(
                run.logged("started v2"),
                1,
                "the new grants before the new version: {:?}",
                run.seen
            );
        }
        run.logged("v2 not_granted") > 0
    });
    assert_eq!(run.logged("v1 not_granted"), 0, "{:?}", run.seen);
    assert_eq!(sessions(&run), Some(false));
}

/// A plugin installed again from another folder is reloaded from it and
/// watched there; its old folder no longer is.
#[test]
fn a_plugin_installed_again_is_watched_in_its_new_folder() {
    let root = folder("moved");
    let mut editor = Editor::with_config(root.join("config"));
    let old = install(
        &mut editor,
        &root.join("first"),
        "mover",
        &plugin_source("v1", &[]),
    );
    let mut run = Run::start(editor);
    assert_eq!(run.line(":kept"), Ok(json!("v1")));

    let new = install(
        &mut run.app.world_mut().resource_mut::<Core>().editor,
        &root.join("second"),
        "mover",
        &plugin_source("v2", &[]),
    );
    run.until("reloaded", |run| run.logged("started v2") == 1);
    assert_eq!(run.line(":kept"), Ok(json!("v2")));

    std::fs::write(old.join("src/lib.ox"), plugin_source("v3", &[])).unwrap();
    let start = Instant::now();
    while start.elapsed() < oxeon_editor_app::WATCH_EVERY * 4 {
        std::thread::sleep(Duration::from_millis(10));
        run.frame();
    }
    assert_eq!(run.logged("started v3"), 0, "{:?}", run.seen);

    std::fs::write(new.join("src/lib.ox"), plugin_source("v4", &[])).unwrap();
    run.until("reloaded again", |run| run.logged("started v4") == 1);
}

/// Several plugins changed at once are all reloaded, at most
/// `MAX_BUILDS` building at a time.
#[test]
fn plugins_changed_together_all_reload() {
    let root = folder("together");
    let mut editor = Editor::with_config(root.join("config"));
    let names = ["first", "second", "third", "fourth"];
    let dirs: Vec<PathBuf> = names
        .iter()
        .map(|name| {
            install(
                &mut editor,
                &root,
                name,
                &plugin_source(&format!("{name} v1"), &[]),
            )
        })
        .collect();
    let mut run = Run::start(editor);
    for (name, dir) in names.iter().zip(&dirs) {
        std::fs::write(
            dir.join("src/lib.ox"),
            plugin_source(&format!("{name} v2"), &[]),
        )
        .unwrap();
    }
    run.until("all reloaded", |run| {
        names
            .iter()
            .all(|name| run.logged(&format!("started {name} v2")) == 1)
    });
    assert!(run.seen.refused.is_empty(), "{:?}", run.seen);
}

/// The old version's observers go with it: an event after the reload is
/// heard by the new version only, once.
#[test]
fn the_old_versions_observers_hear_nothing() {
    let listener = |version: &str| {
        format!(
            "use bevy::prelude::*;\n\nfn heard(_e: On<editor::ThemeChanged>) {{\n    info!(\"heard {version}\");\n}}\n\nfn start() {{\n    info!(\"started {version}\");\n}}\n\npub fn plugin(app: &mut App) {{\n    app.add_systems(Startup, start);\n    app.add_observer(heard);\n}}\n"
        )
    };
    let root = folder("observers");
    let mut editor = Editor::with_config(root.join("config"));
    let dir = install(&mut editor, &root, "listening", &listener("v1"));
    let mut run = Run::start(editor);
    assert_eq!(run.logged("started v1"), 1, "{:?}", run.seen);

    std::fs::write(dir.join("src/lib.ox"), listener("v2")).unwrap();
    run.until("reloaded", |run| run.logged("started v2") == 1);
    let editor = &mut run.app.world_mut().resource_mut::<Core>().editor;
    let theme = editor.call_json(json!({ "call": "theme.get" })).unwrap();
    editor
        .call_json(
            json!({ "call": "theme.define", "name": "mine.again", "tokens": theme["tokens"] }),
        )
        .unwrap();
    run.line(":theme mine.again").unwrap();
    run.frames(3);
    assert_eq!(run.logged("heard v2"), 1, "{:?}", run.seen);
    assert_eq!(run.logged("heard v1"), 0, "{:?}", run.seen);
}

/// `:uninstall` takes a plugin out of the running editor: its panel closes
/// and its commands go at once, its calls are refused, its systems stop,
/// and its folder is no longer watched. The other plugins run on.
#[test]
fn an_uninstalled_plugin_stops_running() {
    let root = folder("uninstall");
    let mut editor = Editor::with_config(root.join("config"));
    let dir = install(&mut editor, &root, "leaving", &plugin_source("v1", &[]));
    let ticking = root.join("ticking");
    std::fs::create_dir_all(ticking.join("src")).unwrap();
    manifest(&ticking, "\"read\"");
    std::fs::write(ticking.join("src/lib.ox"), caller_source("t1")).unwrap();
    editor
        .run_line(&format!(":install \"{}\" read", ticking.display()))
        .unwrap();
    let mut run = Run::start(editor);
    assert_eq!(run.line(":kept"), Ok(json!("v1")));
    assert_eq!(run.panels().len(), 1);
    run.until("ticking", |run| run.logged("t1 not_granted") > 0);
    let panel = bevy_ecs::entity::Entity::from_bits(run.panels()[0].1);

    let removed = run.line(":uninstall ticking").unwrap();
    assert_eq!(removed["name"], "ticking");
    run.frames(3);
    assert!(
        run.app
            .world()
            .resource::<Core>()
            .running("ticking")
            .is_none()
    );
    let ticks = run.logged("t1 not_granted");
    run.frames(5);
    assert_eq!(run.logged("t1 not_granted"), ticks, "{:?}", run.seen);
    let loaded = &run.app.world().resource::<LoadedPlugins>().0;
    assert_eq!(loaded.len(), 1, "{loaded:?}");

    let removed = run.line(":uninstall leaving").unwrap();
    assert_eq!(removed["name"], "leaving");
    assert_eq!(run.line(":kept").unwrap_err().code, "unknown_command");
    assert!(run.panels().is_empty());
    run.frames(3);
    assert!(
        run.app.world().get_entity(panel).is_err(),
        "its panel's node"
    );
    assert!(
        run.app
            .world()
            .resource::<Core>()
            .running("leaving")
            .is_none()
    );
    assert_eq!(run.line(":plugins"), Ok(json!([])));

    // Its folder changing loads nothing.
    std::fs::write(dir.join("src/lib.ox"), plugin_source("v2", &[])).unwrap();
    let start = Instant::now();
    while start.elapsed() < oxeon_editor_app::WATCH_EVERY * 4 {
        std::thread::sleep(Duration::from_millis(10));
        run.frame();
    }
    assert_eq!(run.logged("started v2"), 0, "{:?}", run.seen);
    assert!(run.seen.refused.is_empty(), "{:?}", run.seen);
}

/// A plugin that opens its panel and registers its command every tick.
const PERSISTENT: &str = r#"use bevy::prelude::*;
use editor::Json;
use editor::command;

fn tick() {
    match editor::ui::panel("main", "Main", "left") {
        Ok(_) => info!("panel ok"),
        Err(e) => info!("panel {}", e.code),
    }
    match command::register("again", "Again.", Vec::new(), "again") {
        Ok(_) => info!("command ok"),
        Err(e) => info!("command {}", e.code),
    }
}

pub fn again() {
    command::reply(Json::Str("again".to_string())).unwrap();
}

pub fn plugin(app: &mut App) {
    app.add_systems(Update, tick);
}
"#;

/// Uninstalled between frames, a plugin whose systems open a panel and
/// register a command every tick is refused from the uninstall on, in the
/// frame before it's taken out of the world: its panel stays closed and
/// its command gone. Installed again before then, it's still taken out,
/// and loads at the next start, as any install does.
#[test]
fn an_uninstalled_plugin_is_refused_before_it_is_taken_out() {
    let root = folder("uninstall-refused");
    let mut editor = Editor::with_config(root.join("config"));
    let dir = install(&mut editor, &root, "persistent", PERSISTENT);
    let mut run = Run::start(editor);
    run.until("ticking", |run| run.logged("panel ok") > 0);
    assert_eq!(run.panels().len(), 1);
    assert_eq!(run.line(":again"), Ok(json!("again")));

    let refused = run.logged("panel not_granted");
    run.line(":uninstall persistent").unwrap();
    assert!(run.panels().is_empty());
    // Installed again before the frame's end.
    run.line(&format!(":install \"{}\" read", dir.display()))
        .unwrap();
    run.frame();
    assert!(
        run.logged("panel not_granted") > refused,
        "its system ran, refused: {:?}",
        run.seen
    );
    assert!(run.panels().is_empty(), "{:?}", run.panels());
    assert_eq!(run.line(":again").unwrap_err().code, "unknown_command");
    let core = run.app.world().resource::<Core>();
    assert!(core.running("persistent").is_none());
    assert!(!core.editor.uninstalling("persistent"));
    // Its systems go as the next frame starts its update, at most one
    // tick of theirs (refused) on the way.
    run.frame();
    assert!(run.panels().is_empty());
    let ticks = |run: &Run| run.logged("panel ok") + run.logged("panel not_granted");
    let before = ticks(&run);
    run.frames(5);
    assert_eq!(ticks(&run), before, "{:?}", run.seen);
    assert!(run.panels().is_empty());
    // Still installed: it loads at the next start.
    let names: Vec<String> = run
        .app
        .world()
        .resource::<Core>()
        .editor
        .installed()
        .unwrap()
        .into_iter()
        .map(|entry| entry.name)
        .collect();
    assert_eq!(names, ["persistent"]);
}
