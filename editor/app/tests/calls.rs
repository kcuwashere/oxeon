//! Plugins' calls to the editor (docs/EDITOR.md, "Running in the editor"):
//! the `editor` library over `oxeon_editor`, each call made as the plugin
//! with its approved grants.

use std::path::{Path, PathBuf};

use bevy_app::App;
use bevy_ecs::message::{Message, Messages};
use oxeon::{ModLog, ModReport};
use oxeon_editor::Editor;

fn folder(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("calls-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Writes plugin `name` into `root/name`, asking for `grants`, with `lib`
/// as its `src/lib.ox`, and installs it with `approved`.
fn plugin(editor: &mut Editor, root: &Path, name: &str, grants: &str, approved: &str, lib: &str) {
    let dir = root.join(name);
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(
        dir.join("Oxeon.toml"),
        format!(
            "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nkind = \"mod\"\n\n[editor]\napi = 0\n\n[sandbox]\neditor = [{grants}]\n"
        ),
    )
    .unwrap();
    std::fs::write(dir.join("src/lib.ox"), lib).unwrap();
    editor
        .run_line(&format!(":install \"{}\" {approved}", dir.display()))
        .unwrap();
}

/// A plugin whose system runs `body` every frame.
fn system(body: &str) -> String {
    format!(
        "use bevy::prelude::*;\n\nfn tick() {{\n{body}\n}}\n\npub fn plugin(app: &mut App) {{\n    app.add_systems(Update, tick);\n}}\n"
    )
}

/// What the plugins logged and the reports, after `frames` frames.
fn run(editor: Editor, frames: usize) -> (Vec<(String, String)>, Vec<ModReport>) {
    let mut app = oxeon_editor_app::app(editor);
    app.finish();
    app.cleanup();
    let (mut logs, mut reports) = (Vec::new(), Vec::new());
    for _ in 0..frames {
        app.update();
        logs.extend(
            drain::<ModLog>(&mut app)
                .into_iter()
                .map(|log| (log.name, log.text)),
        );
        reports.extend(drain::<ModReport>(&mut app));
    }
    (logs, reports)
}

fn drain<M: Message + Clone>(app: &mut App) -> Vec<M> {
    app.world_mut()
        .resource_mut::<Messages<M>>()
        .drain()
        .collect()
}

fn logged(logs: &[(String, String)], name: &str, text: &str) -> usize {
    logs.iter().filter(|(n, t)| n == name && t == text).count()
}

/// Logs the outcome of `call`: `ok <len>` or the error's code.
const OUTCOME: &str = "match {call} {\n        Ok(value) => info!(\"ok {}\", value.len()),\n        Err(e) => info!(\"{}\", e.code),\n    }";

fn outcome(call: &str) -> String {
    format!("    {}", OUTCOME.replace("{call}", call))
}

/// A call needing `read` succeeds for a plugin approved `read`, and is
/// refused `not_granted` for one that wasn't; a typed call's errors are
/// the core's (`world.get` with no session).
#[test]
fn a_call_is_made_as_the_plugin_with_its_grants() {
    let root = folder("grants");
    let mut editor = Editor::with_config(root.join("config"));
    let body = format!(
        "{}\n{}",
        outcome("editor::log::list()"),
        outcome("editor::world::get(7, 42)")
    );
    plugin(
        &mut editor,
        &root,
        "reader",
        "\"read\"",
        "read",
        &system(&body),
    );
    plugin(&mut editor, &root, "blind", "", "", &system(&body));

    let (logs, reports) = run(editor, 3);
    assert!(logged(&logs, "reader", "ok 0") >= 2, "{logs:?} {reports:?}");
    assert!(logged(&logs, "reader", "no_session") >= 2, "{logs:?}");
    assert!(logged(&logs, "blind", "not_granted") >= 4, "{logs:?}");
    assert_eq!(logged(&logs, "blind", "ok 0"), 0, "{logs:?}");
}

/// Malformed requests and too many calls are answered with errors: the
/// plugin's system runs on, and so does the editor.
#[test]
fn bad_requests_are_errors_not_traps() {
    let root = folder("bad");
    let mut editor = Editor::with_config(root.join("config"));
    let body = format!(
        "{}\n{}\n{}\n    let mut refused = 0;\n    for _ in 0..70 {{\n        if let Err(e) = editor::log::list() {{\n            if e.code == \"too_many_calls\" {{\n                refused += 1;\n            }}\n        }}\n    }}\n    info!(\"refused {{}}\", refused);",
        outcome("editor::call_text(\"{not json\")"),
        outcome("editor::call_text(\"{\\\"call\\\": \\\"no.such\\\"}\")"),
        outcome(
            "editor::call(&editor::Json::Object(vec![(\"call\".to_string(), editor::Json::Str(\"log.list\".to_string()))]))"
        ),
    );
    plugin(
        &mut editor,
        &root,
        "clumsy",
        "\"read\"",
        "read",
        &system(&body),
    );

    let (logs, reports) = run(editor, 3);
    assert!(
        logged(&logs, "clumsy", "bad_call") >= 4,
        "{logs:?} {reports:?}"
    );
    // 3 calls before the loop: 61 of its 70 are past the 64.
    assert!(logged(&logs, "clumsy", "refused 9") >= 2, "{logs:?}");
    assert!(
        !reports.iter().any(|r| matches!(r, ModReport::Failed(_))),
        "{reports:?}"
    );
}

/// The core is lent to each call of a plugin's and comes back: every
/// frame's call is answered as the plugin, and after the frames the app's
/// core is the one it started with (its configuration folder, its
/// plugins), not the stand-in.
#[test]
fn the_core_comes_back_after_each_call() {
    let root = folder("back");
    let mut editor = Editor::with_config(root.join("config"));
    plugin(
        &mut editor,
        &root,
        "reader",
        "\"read\"",
        "read",
        &system(&outcome("editor::log::list()")),
    );
    let mut app = oxeon_editor_app::app(editor);
    app.finish();
    app.cleanup();
    let mut logs = Vec::new();
    for _ in 0..5 {
        app.update();
        logs.extend(
            drain::<ModLog>(&mut app)
                .into_iter()
                .map(|l| (l.name, l.text)),
        );
    }
    assert!(logged(&logs, "reader", "ok 0") >= 4, "{logs:?}");
    let core = app.world().resource::<oxeon_editor_app::Core>();
    let installed = core.editor.installed().unwrap();
    assert_eq!(installed.len(), 1);
}

/// A call outside a system or observer (in `plugin`) is `unavailable`.
#[test]
fn a_call_outside_a_system_is_unavailable() {
    let root = folder("outside");
    let mut editor = Editor::with_config(root.join("config"));
    let lib = format!(
        "use bevy::prelude::*;\n\npub fn plugin(app: &mut App) {{\n{}\n}}\n",
        outcome("editor::log::list()")
    );
    plugin(&mut editor, &root, "early", "\"read\"", "read", &lib);

    let (logs, reports) = run(editor, 2);
    assert_eq!(
        logged(&logs, "early", "unavailable"),
        1,
        "{logs:?} {reports:?}"
    );
}

/// The library's JSON: parsed and printed back, escapes and big numbers
/// kept; malformed or too deeply nested text is an error.
#[test]
fn the_library_reads_and_writes_json() {
    let root = folder("json");
    let mut editor = Editor::with_config(root.join("config"));
    let body = r#"    let v = editor::json::parse(" {\"a\": [18446744073709551615, -1.5e3, \"\\u00e9\\n\\\"\\ud83d\\ude00\", true, null], \"b\": {}} ").unwrap();
    info!("{}", v.to_text());
    info!("{}", v.get("a").unwrap().at(0).unwrap().as_u64().unwrap());
    info!("{}", editor::json::parse("[1,").is_err());
    info!("{}", editor::json::parse(&"[".repeat(200)).is_err());"#;
    plugin(&mut editor, &root, "parser", "", "", &system(body));

    let (logs, reports) = run(editor, 3);
    let texts: Vec<&str> = logs.iter().take(4).map(|(_, t)| t.as_str()).collect();
    assert_eq!(
        texts,
        [
            "{\"a\":[18446744073709551615,-1.5e3,\"é\\n\\\"😀\",true,null],\"b\":{}}",
            "18446744073709551615",
            "true",
            "true",
        ],
        "{reports:?}"
    );
}
