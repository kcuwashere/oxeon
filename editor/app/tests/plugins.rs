//! Plugins running in the editor (docs/EDITOR.md, "Running in the
//! editor"): at start the app loads every plugin in `Plugins.lock`, each
//! checked again by the core, as a mod; a refused one is reported and not
//! run.

use std::path::{Path, PathBuf};

use bevy_app::App;
use bevy_ecs::message::{Message, Messages};
use oxeon::{ModLog, ModReport};
use oxeon_editor::{Editor, EditorGrant};
use oxeon_editor_app::{LoadedPlugins, PluginRefused};

/// An empty folder of the test's own.
fn folder(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("plugins-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Writes plugin `name` into `root/name`: for API level `api`, asking for
/// `grants`, with `lib` as its `src/lib.ox`.
fn write_plugin(root: &Path, name: &str, api: u32, grants: &str, lib: &str) -> PathBuf {
    let dir = root.join(name);
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(
        dir.join("Oxeon.toml"),
        format!(
            "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nkind = \"mod\"\n\n[editor]\napi = {api}\n\n[sandbox]\neditor = [{grants}]\n"
        ),
    )
    .unwrap();
    std::fs::write(dir.join("src/lib.ox"), lib).unwrap();
    dir
}

/// A plugin whose system logs `text` every frame.
fn logs(text: &str) -> String {
    format!(
        "use bevy::prelude::*;\n\nfn tick() {{\n    info!(\"{text}\");\n}}\n\npub fn plugin(app: &mut App) {{\n    app.add_systems(Update, tick);\n}}\n"
    )
}

fn install(editor: &mut Editor, dir: &Path, grants: &str) {
    editor
        .run_line(&format!(":install \"{}\" {grants}", dir.display()))
        .unwrap();
}

/// The app around `editor`, after `frames` frames, with the messages of
/// type `M` sent meanwhile.
fn run(editor: Editor, frames: usize) -> (App, Seen) {
    let mut app = oxeon_editor_app::app(editor);
    app.finish();
    app.cleanup();
    let mut seen = Seen::default();
    for _ in 0..frames {
        app.update();
        seen.refused.extend(drain::<PluginRefused>(&mut app));
        seen.reports.extend(drain::<ModReport>(&mut app));
        seen.logs.extend(
            drain::<ModLog>(&mut app)
                .into_iter()
                .map(|log| (log.name, log.text)),
        );
    }
    (app, seen)
}

#[derive(Default, Debug)]
struct Seen {
    refused: Vec<PluginRefused>,
    reports: Vec<ModReport>,
    logs: Vec<(String, String)>,
}

impl Seen {
    fn loaded(&self, name: &str) -> bool {
        self.reports
            .iter()
            .any(|r| matches!(r, ModReport::Loaded { name: n, .. } if n == name))
    }

    fn logged(&self, name: &str) -> usize {
        self.logs.iter().filter(|(n, _)| n == name).count()
    }
}

fn drain<M: Message + Clone>(app: &mut App) -> Vec<M> {
    app.world_mut()
        .resource_mut::<Messages<M>>()
        .drain()
        .collect()
}

/// A plugin installed loads at start, built with its modules and
/// dependencies into one module, and its systems run in the editor's
/// frames, with the grants approved.
#[test]
fn a_locked_plugin_loads_and_its_system_runs() {
    let root = folder("loads");
    let common = root.join("common");
    std::fs::create_dir_all(common.join("src")).unwrap();
    std::fs::write(
        common.join("Oxeon.toml"),
        "[package]\nname = \"common\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    std::fs::write(
        common.join("src/lib.ox"),
        "pub fn greeting() -> String {\n    \"hello from common\".to_string()\n}\n",
    )
    .unwrap();
    let dir = write_plugin(
        &root,
        "ticker",
        0,
        "\"read\"",
        "use bevy::prelude::*;\n\nmod words;\n\nfn tick() {\n    info!(\"{} and {}\", words::word(), common::greeting());\n}\n\npub fn plugin(app: &mut App) {\n    app.add_systems(Update, tick);\n}\n",
    );
    std::fs::write(
        dir.join("src/words.ox"),
        "pub fn word() -> &'static str {\n    \"tick\"\n}\n",
    )
    .unwrap();
    let manifest = std::fs::read_to_string(dir.join("Oxeon.toml")).unwrap();
    std::fs::write(
        dir.join("Oxeon.toml"),
        format!("{manifest}\n[dependencies]\ncommon = {{ path = \"../common\" }}\n"),
    )
    .unwrap();
    let mut editor = Editor::with_config(root.join("config"));
    install(&mut editor, &dir, "read");

    let (app, seen) = run(editor, 6);
    assert!(seen.refused.is_empty(), "{seen:?}");
    assert!(seen.loaded("ticker"), "{seen:?}");
    assert!(seen.logged("ticker") >= 2, "{seen:?}");
    assert!(
        seen.logs
            .contains(&("ticker".to_owned(), "tick and hello from common".to_owned())),
        "{seen:?}"
    );
    let loaded = &app.world().resource::<LoadedPlugins>().0;
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].name(), "ticker");
    assert_eq!(loaded[0].grants(), [EditorGrant::Read]);
}

/// A plugin the core refuses at start (grants that grew since they were
/// approved, an API level the editor doesn't support) isn't run, and the
/// refusal is reported with its code; the others load.
#[test]
fn a_refused_plugin_is_reported_and_not_run() {
    let root = folder("refused");
    let mut editor = Editor::with_config(root.join("config"));
    let grown = write_plugin(&root, "grown", 0, "\"read\"", &logs("grown"));
    install(&mut editor, &grown, "read");
    let level = write_plugin(&root, "level", 0, "\"read\"", &logs("level"));
    install(&mut editor, &level, "read");
    let fine = write_plugin(&root, "fine", 0, "", &logs("fine"));
    install(&mut editor, &fine, "");
    // Changed since: one asks for more, the other targets another level.
    write_plugin(&root, "grown", 0, "\"read\", \"edit\"", &logs("grown"));
    write_plugin(
        &root,
        "level",
        oxeon_editor::API_LEVEL + 1,
        "\"read\"",
        &logs("level"),
    );

    let (app, seen) = run(editor, 6);
    let refused: Vec<(Option<&str>, &str)> = seen
        .refused
        .iter()
        .map(|r| (r.plugin.as_deref(), r.error.code.as_str()))
        .collect();
    assert_eq!(
        refused,
        [(Some("grown"), "grants_grew"), (Some("level"), "api_level")]
    );
    assert!(
        seen.refused[0].error.message.contains("`edit`"),
        "{:?}",
        seen.refused[0]
    );
    assert!(seen.loaded("fine"), "{seen:?}");
    assert!(seen.logged("fine") >= 2, "{seen:?}");
    for name in ["grown", "level"] {
        assert!(!seen.loaded(name), "{seen:?}");
        assert_eq!(seen.logged(name), 0, "{seen:?}");
    }
    let loaded: Vec<&str> = app
        .world()
        .resource::<LoadedPlugins>()
        .0
        .iter()
        .map(|p| p.name())
        .collect();
    assert_eq!(loaded, ["fine"]);
}

/// A plugin that doesn't compile is reported with its errors, at its file,
/// and the others run.
#[test]
fn a_plugin_that_does_not_compile_is_reported() {
    let root = folder("broken");
    let mut editor = Editor::with_config(root.join("config"));
    let broken = write_plugin(
        &root,
        "broken",
        0,
        "",
        "use bevy::prelude::*;\n\nfn tick() {\n    let n: u32 = \"no\";\n}\n\npub fn plugin(app: &mut App) {\n    app.add_systems(Update, tick);\n}\n",
    );
    install(&mut editor, &broken, "");
    let fine = write_plugin(&root, "fine", 0, "", &logs("fine"));
    install(&mut editor, &fine, "");

    let (app, seen) = run(editor, 6);
    let errors = seen
        .reports
        .iter()
        .find_map(|r| match r {
            ModReport::CompileFailed { name, errors, .. } if name == "broken" => Some(errors),
            _ => None,
        })
        .unwrap_or_else(|| panic!("{seen:?}"));
    assert!(
        errors[0].contains("lib.ox:4:") && errors[0].contains("E0308"),
        "{errors:?}"
    );
    assert!(seen.loaded("fine"), "{seen:?}");
    let loaded: Vec<&str> = app
        .world()
        .resource::<LoadedPlugins>()
        .0
        .iter()
        .map(|p| p.name())
        .collect();
    assert_eq!(loaded, ["fine"]);
}

/// Without a configuration folder, the app starts with no plugin.
#[test]
fn no_config_no_plugins() {
    let (app, seen) = run(Editor::new(), 2);
    assert!(
        seen.refused.is_empty() && seen.reports.is_empty(),
        "{seen:?}"
    );
    assert!(app.world().resource::<LoadedPlugins>().0.is_empty());
}
