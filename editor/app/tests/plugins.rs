//! Plugins running in the editor (docs/EDITOR.md, "Running in the
//! editor"): at start the app loads every plugin in `Plugins.lock`, each
//! checked again by the core, as a mod; a refused one is reported and not
//! run.

use std::path::{Path, PathBuf};

use bevy_app::App;
use bevy_ecs::message::{Message, Messages};
use oxeon::{ModFailureKind, ModLog, ModReport, OxeonBindings};
use oxeon_editor::{Editor, EditorGrant};
use oxeon_editor_app::{BuildFailed, LoadedPlugins, PluginBuild, PluginRefused};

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
    run_with(editor, PluginBuild::default(), frames)
}

/// [`run`], building plugins as `build` says.
fn run_with(editor: Editor, build: PluginBuild, frames: usize) -> (App, Seen) {
    let mut app = oxeon_editor_app::app(editor);
    app.insert_resource(build);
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
    let common = root.join("ticker/common");
    std::fs::create_dir_all(common.join("src")).unwrap();
    std::fs::write(
        common.join("Oxeon.toml"),
        "[package]\nname = \"common\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    std::fs::write(
        common.join("src/lib.ox"),
        // (A resource of its own: shared with the plugins depending on it,
        // under the name the editor hands over, not the module's own list.)
        "use bevy::prelude::*;\n\n#[derive(Resource, Default)]\npub struct Ticks(pub u32);\n\npub fn greeting() -> String {\n    \"hello from common\".to_string()\n}\n",
    )
    .unwrap();
    let dir = write_plugin(
        &root,
        "ticker",
        0,
        "\"read\"",
        "use bevy::prelude::*;\n\nmod words;\n\nfn tick() {\n    info!(\"{} and {}\", words::word(), common::greeting());\n}\n\npub fn plugin(app: &mut App) {\n    app.init_resource::<common::Ticks>();\n    app.add_systems(Update, tick);\n}\n",
    );
    std::fs::write(
        dir.join("src/words.ox"),
        "pub fn word() -> &'static str {\n    \"tick\"\n}\n",
    )
    .unwrap();
    let manifest = std::fs::read_to_string(dir.join("Oxeon.toml")).unwrap();
    std::fs::write(
        dir.join("Oxeon.toml"),
        format!("{manifest}\n[dependencies]\ncommon = {{ path = \"common\" }}\n"),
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

/// Two plugins each bundling a `common/` of their own, at the same path in
/// their folders: two folders, so two crates, as for two Rust plugins with
/// two path dependencies. Each has its own `Ticks`, counting its own frames
/// (shared, the second would count on from the first's).
#[test]
fn plugins_bundling_their_own_common_dont_share_it() {
    let root = folder("own-common");
    let mut editor = Editor::with_config(root.join("config"));
    for name in ["one", "two"] {
        let dir = write_plugin(
            &root,
            name,
            0,
            "",
            &format!(
                "use bevy::prelude::*;\n\nfn tick(mut t: ResMut<common::Ticks>) {{\n    t.0 += 1;\n    info!(\"{name} {{}}\", t.0);\n}}\n\npub fn plugin(app: &mut App) {{\n    app.init_resource::<common::Ticks>();\n    app.add_systems(Update, tick);\n}}\n"
            ),
        );
        let common = dir.join("common");
        std::fs::create_dir_all(common.join("src")).unwrap();
        std::fs::write(
            common.join("Oxeon.toml"),
            "[package]\nname = \"common\"\nversion = \"0.1.0\"\n",
        )
        .unwrap();
        std::fs::write(
            common.join("src/lib.ox"),
            "use bevy::prelude::*;\n\n#[derive(Resource, Default)]\npub struct Ticks(pub u32);\n",
        )
        .unwrap();
        let manifest = std::fs::read_to_string(dir.join("Oxeon.toml")).unwrap();
        std::fs::write(
            dir.join("Oxeon.toml"),
            format!("{manifest}\n[dependencies]\ncommon = {{ path = \"common\" }}\n"),
        )
        .unwrap();
        install(&mut editor, &dir, "");
    }
    let (_, seen) = run(editor, 6);
    assert!(seen.refused.is_empty(), "{seen:?}");
    for name in ["one", "two"] {
        assert!(seen.loaded(name), "{seen:?}");
        let counts: Vec<&str> = seen
            .logs
            .iter()
            .filter(|(n, _)| n == name)
            .map(|(_, text)| text.as_str())
            .collect();
        assert!(counts.len() >= 2, "{seen:?}");
        assert_eq!(
            counts[..2],
            [format!("{name} 1"), format!("{name} 2")],
            "{seen:?}"
        );
    }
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

/// Appends `text` to plugin `dir`'s `Oxeon.toml`.
fn append_manifest(dir: &Path, text: &str) {
    let path = dir.join("Oxeon.toml");
    let manifest = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, format!("{manifest}\n{text}")).unwrap();
}

/// A plugin is built from the `Oxeon.toml` the core checked: one that asks
/// for more grants after the check and before the build isn't built, and
/// isn't loaded.
#[test]
fn a_manifest_changed_after_the_check_is_not_built() {
    let root = folder("changed");
    let mut editor = Editor::with_config(root.join("config"));
    let dir = write_plugin(&root, "sly", 0, "\"read\"", &logs("sly"));
    install(&mut editor, &dir, "read");
    let package = editor.plugin_package("sly").unwrap();
    write_plugin(&root, "sly", 0, "\"read\", \"edit\"", &logs("sly"));

    let prelude = {
        let mut app = oxeon_editor_app::app(Editor::new());
        app.finish();
        app.world().resource::<OxeonBindings>().prelude.clone()
    };
    match oxeon_editor_app::build(&package, &prelude, &PluginBuild::default()) {
        Err(BuildFailed::Refused(error)) => {
            assert_eq!(error.code, "plugin_changed", "{error:?}");
        }
        other => panic!("{other:?}"),
    }
}

/// A plugin's path dependency outside its own folder is refused, at
/// install and at start, even through a link inside the folder.
#[test]
fn a_path_dependency_outside_the_plugin_is_refused() {
    let root = folder("outside");
    let common = root.join("common");
    std::fs::create_dir_all(common.join("src")).unwrap();
    std::fs::write(
        common.join("Oxeon.toml"),
        "[package]\nname = \"common\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    std::fs::write(common.join("src/lib.ox"), "pub fn f() {}\n").unwrap();
    let mut editor = Editor::with_config(root.join("config"));

    let up = write_plugin(&root, "up", 0, "", &logs("up"));
    append_manifest(&up, "[dependencies]\ncommon = { path = \"../common\" }\n");
    let error = editor
        .run_line(&format!(":install \"{}\"", up.display()))
        .unwrap_err();
    assert_eq!(error.code, "bad_dependency", "{error:?}");
    assert!(
        error.message.contains("outside the plugin's folder"),
        "{error:?}"
    );

    #[cfg(unix)]
    {
        let linked = write_plugin(&root, "linked", 0, "", &logs("linked"));
        std::os::unix::fs::symlink(&common, linked.join("common")).unwrap();
        append_manifest(&linked, "[dependencies]\ncommon = { path = \"common\" }\n");
        let error = editor
            .run_line(&format!(":install \"{}\"", linked.display()))
            .unwrap_err();
        // Reading the folder's files (once, for its digest and manifest)
        // refuses the link before its dependencies are looked at.
        assert_eq!(error.code, "bad_plugin", "{error:?}");
        assert!(
            error.message.contains("outside the plugin's folder"),
            "{error:?}"
        );
    }

    // Installed without, then given one: refused at start.
    let later = write_plugin(&root, "later", 0, "", &logs("later"));
    install(&mut editor, &later, "");
    append_manifest(
        &later,
        "[dependencies]\ncommon = { path = \"../common\" }\n",
    );
    let (_, seen) = run(editor, 3);
    let refused: Vec<(Option<&str>, &str)> = seen
        .refused
        .iter()
        .map(|r| (r.plugin.as_deref(), r.error.code.as_str()))
        .collect();
    assert_eq!(refused, [(Some("later"), "bad_dependency")]);
    assert!(!seen.loaded("later"), "{seen:?}");
}

/// A plugin's git dependency is pinned to a commit by its `Oxeon.lock`:
/// without one it's refused.
#[test]
fn an_unpinned_git_dependency_is_refused() {
    let root = folder("unpinned");
    let mut editor = Editor::with_config(root.join("config"));
    let dir = write_plugin(&root, "loose", 0, "", &logs("loose"));
    append_manifest(
        &dir,
        "[dependencies]\nfar = { git = \"https://example.com/far\", branch = \"main\" }\n",
    );
    let error = editor
        .run_line(&format!(":install \"{}\"", dir.display()))
        .unwrap_err();
    assert_eq!(error.code, "bad_dependency", "{error:?}");
    assert!(error.message.contains("isn't pinned"), "{error:?}");
}

/// A plugin's memory and time limits hold for the module the editor
/// compiled ahead of time: one that allocates past its memory and one that
/// never returns fail and are disabled, and the editor and its other
/// plugins keep running.
#[test]
fn a_plugin_past_its_limits_is_stopped_and_the_editor_runs_on() {
    let root = folder("limits");
    let mut editor = Editor::with_config(root.join("config"));
    let hungry = write_plugin(
        &root,
        "hungry",
        0,
        "",
        "use bevy::prelude::*;\n\nfn eat() {\n    let v: Vec<u8> = vec![1u8; 64 << 20];\n    info!(\"{}\", v.len());\n}\n\npub fn plugin(app: &mut App) {\n    app.add_systems(Update, eat);\n}\n",
    );
    install(&mut editor, &hungry, "");
    let spin = write_plugin(
        &root,
        "spin",
        0,
        "",
        "use bevy::prelude::*;\n\nfn spin() {\n    let mut n: u64 = 0;\n    loop {\n        n = n.wrapping_add(1);\n    }\n}\n\npub fn plugin(app: &mut App) {\n    app.add_systems(Update, spin);\n}\n",
    );
    install(&mut editor, &spin, "");
    let fine = write_plugin(&root, "fine", 0, "", &logs("fine"));
    install(&mut editor, &fine, "");

    let (_, seen) = run(editor, 6);
    let failed = |name: &str| -> Vec<ModFailureKind> {
        seen.reports
            .iter()
            .filter_map(|r| match r {
                ModReport::Failed(f) if f.name == name => Some(f.kind),
                _ => None,
            })
            .collect()
    };
    assert_eq!(failed("hungry"), [ModFailureKind::OutOfMemory], "{seen:?}");
    let spun = failed("spin");
    assert!(
        matches!(
            spun.as_slice(),
            [ModFailureKind::OutOfFuel | ModFailureKind::TimedOut]
        ),
        "{seen:?}"
    );
    assert_eq!(seen.logged("hungry"), 0, "{seen:?}");
    assert!(seen.logged("fine") >= 5, "{seen:?}");
}

/// A plugin whose build outlasts the deadline (its compile slowed by the
/// test hook to "never ends") is refused with `build_timed_out`: the
/// editor starts without waiting for it, and the plugins after it load.
#[test]
fn a_plugin_not_built_by_the_deadline_is_left_out() {
    let root = folder("deadline");
    let mut editor = Editor::with_config(root.join("config"));
    for name in ["stuck", "quick"] {
        let dir = write_plugin(&root, name, 0, "\"read\"", &logs(name));
        install(&mut editor, &dir, "read");
    }
    // Long enough for `quick` on a slow machine (it takes ~0.1 s here).
    let deadline = std::time::Duration::from_secs(10);
    let build = PluginBuild {
        deadline,
        slow_down: vec![("stuck".to_owned(), std::time::Duration::from_secs(3600))],
        ..Default::default()
    };

    let start = std::time::Instant::now();
    let (app, seen) = run_with(editor, build, 4);
    // Start waited the deadline for `stuck`, not its hour.
    assert!(start.elapsed() < deadline * 3, "{:?}", start.elapsed());
    let [refused] = &seen.refused[..] else {
        panic!("{seen:?}")
    };
    assert_eq!(refused.plugin.as_deref(), Some("stuck"));
    assert_eq!(refused.error.code, "build_timed_out");
    assert_eq!(
        refused.error.message,
        "plugin `stuck` wasn't built within 10 s, so the editor started without it (a longer deadline: `oxeon-editor --build-deadline <seconds>`)"
    );
    assert!(!seen.loaded("stuck"), "{seen:?}");
    assert!(seen.loaded("quick"), "{seen:?}");
    assert!(seen.logged("quick") >= 2, "{seen:?}");
    let loaded = &app.world().resource::<LoadedPlugins>().0;
    assert_eq!(
        loaded.iter().map(|p| p.name()).collect::<Vec<_>>(),
        ["quick"]
    );
}
