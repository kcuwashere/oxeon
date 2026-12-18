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

/// Logs the outcome of `call`: `ok <len>` (of `log.list`'s `entries`) or
/// the error's code.
const OUTCOME: &str = "match {call} {\n        Ok(value) => info!(\"ok {}\", value.get(\"entries\").unwrap_or(&value).len()),\n        Err(e) => info!(\"{}\", e.code),\n    }";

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
    let body = [
        "editor::log::list()",
        "editor::session::list()",
        "editor::world::get(7, 42)",
        "editor::world::entities(7)",
    ]
    .map(outcome)
    .join("\n");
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
    assert!(logged(&logs, "reader", "ok 0") >= 4, "{logs:?} {reports:?}");
    assert!(logged(&logs, "reader", "no_session") >= 4, "{logs:?}");
    assert!(logged(&logs, "blind", "not_granted") >= 8, "{logs:?}");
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
/// kept, multi-byte UTF-8 beside escapes and quotes copied whole; malformed or too deeply nested text, or half a surrogate pair, is an error.
#[test]
fn the_library_reads_and_writes_json() {
    let root = folder("json");
    let mut editor = Editor::with_config(root.join("config"));
    let body = r#"    let v = editor::json::parse(" {\"a\": [18446744073709551615, -1.5e3, \"\\u00e9\\n\\\"\\ud83d\\ude00\", true, null], \"b\": {}} ").unwrap();
    info!("{}", v.to_text());
    info!("{}", v.get("a").unwrap().at(0).unwrap().as_u64().unwrap());
    info!("{}", editor::json::parse("[1,").is_err());
    info!("{}", editor::json::parse(&"[".repeat(200)).is_err());
    info!("{}", editor::json::parse("\"\\ud83d\\u0041\"").is_err());
    let s = editor::json::parse("\"é\\n😀\\\"日\\u00e9本\\\\ü\"").unwrap();
    info!("{}", s.as_str().unwrap() == "é\n😀\"日é本\\ü");
    info!("{}", s.to_text());"#;
    plugin(&mut editor, &root, "parser", "", "", &system(body));

    let (logs, reports) = run(editor, 3);
    let texts: Vec<&str> = logs.iter().take(7).map(|(_, t)| t.as_str()).collect();
    assert_eq!(
        texts,
        [
            "{\"a\":[18446744073709551615,-1.5e3,\"é\\n\\\"😀\",true,null],\"b\":{}}",
            "18446744073709551615",
            "true",
            "true",
            "true",
            "true",
            "\"é\\n😀\\\"日é本\\\\ü\"",
        ],
        "{reports:?}"
    );
}

/// What only the user may do is refused to a plugin, whatever its grants,
/// also through `command.run`: installing a plugin, inspecting one, listing
/// them.
#[test]
fn a_plugin_cant_do_what_only_the_user_does() {
    let root = folder("user-only");
    let mut editor = Editor::with_config(root.join("config"));
    let source = root.join("reader");
    let run_line = |line: &str| {
        let request = serde_json::json!({ "call": "command.run", "line": line }).to_string();
        let quoted = serde_json::to_string(&request).unwrap();
        outcome(&format!("editor::call_text({quoted})"))
    };
    let body = [
        run_line(&format!(":install \"{}\" full", source.display())),
        run_line(&format!(":inspect \"{}\"", source.display())),
        run_line(":plugins"),
    ]
    .join("\n");
    plugin(
        &mut editor,
        &root,
        "reader",
        "\"full\"",
        "full",
        &system(&body),
    );

    let (logs, reports) = run(editor, 2);
    assert_eq!(
        logged(&logs, "reader", "not_granted"),
        3,
        "{logs:?} {reports:?}"
    );
}

/// A request past 1 MiB is refused `too_large` through the app, and the
/// plugin runs on.
#[test]
fn a_request_past_the_limit_is_refused() {
    let root = folder("large");
    let mut editor = Editor::with_config(root.join("config"));
    let body = format!(
        // (Doubled, so building it costs little fuel.)
        "    let mut pad = String::from(\"x\");\n    for _ in 0..20 {{\n        let copy = pad.clone();\n        pad.push_str(&copy);\n    }}\n{}\n{}",
        outcome(
            "editor::call_text(&format!(\"{{\\\"call\\\":\\\"log.list\\\",\\\"pad\\\":\\\"{}\\\"}}\", pad))"
        ),
        outcome("editor::log::list()"),
    );
    plugin(
        &mut editor,
        &root,
        "large",
        "\"read\"",
        "read",
        &system(&body),
    );

    let (logs, reports) = run(editor, 2);
    assert_eq!(
        logged(&logs, "large", "too_large"),
        1,
        "{logs:?} {reports:?}"
    );
    assert_eq!(logged(&logs, "large", "ok 0"), 1, "{logs:?}");
}

/// A plugin's calls share a time per frame: once a slow one (a game that
/// doesn't answer) has spent it, the rest that frame are `too_slow`, so a
/// plugin can't hold the editor's frame for long; the calls answered from
/// the editor's memory (`UNTIMED_CALLS`) still run. A game's request made
/// by a plugin waits a shorter time than the user's.
#[test]
fn slow_calls_spend_the_plugins_time_per_frame() {
    // Accepts connections (the system's backlog) and never answers.
    let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = silent.local_addr().unwrap().port();
    let root = folder("slow");
    let mut editor = Editor::with_config(root.join("config"));
    let request =
        format!("{{\"call\":\"session.attach\",\"address\":\"127.0.0.1:{port}\",\"token\":\"t\"}}");
    let call = outcome(&format!(
        "editor::call_text({})",
        serde_json::to_string(&request).unwrap()
    ));
    // Then a call the editor answers from its memory, which isn't timed:
    // outside a command's handler, `command.args` is `no_command`.
    let local = outcome("editor::command::args()");
    let body = [call.as_str(), call.as_str(), call.as_str(), local.as_str()].join("\n");
    plugin(
        &mut editor,
        &root,
        "slow",
        "\"sessions\"",
        "sessions",
        &system(&body),
    );

    let started = std::time::Instant::now();
    let (logs, reports) = run(editor, 2);
    let took = started.elapsed();
    assert_eq!(
        logged(&logs, "slow", "unreachable"),
        1,
        "{logs:?} {reports:?}"
    );
    assert_eq!(logged(&logs, "slow", "too_slow"), 2, "{logs:?}");
    assert_eq!(logged(&logs, "slow", "no_command"), 1, "{logs:?}");
    assert!(took < std::time::Duration::from_secs(5), "{took:?}");
    drop(silent);
}

/// The 64 calls are the plugin's per frame, shared by its systems: of two
/// systems making 40 each, the one that runs second gets 16 refused.
#[test]
fn the_call_limit_is_the_plugins_per_frame() {
    let root = folder("shared");
    let mut editor = Editor::with_config(root.join("config"));
    let count = "    let mut refused = 0;\n    for _ in 0..40 {\n        if let Err(e) = editor::log::list() {\n            if e.code == \"too_many_calls\" {\n                refused += 1;\n            }\n        }\n    }\n    info!(\"refused {}\", refused);";
    let lib = format!(
        "use bevy::prelude::*;\n\nfn one() {{\n{count}\n}}\n\nfn two() {{\n{count}\n}}\n\npub fn plugin(app: &mut App) {{\n    app.add_systems(Update, (one, two));\n}}\n"
    );
    plugin(&mut editor, &root, "twice", "\"read\"", "read", &lib);

    let (logs, reports) = run(editor, 3);
    let (zero, sixteen) = (
        logged(&logs, "twice", "refused 0"),
        logged(&logs, "twice", "refused 16"),
    );
    assert!(zero >= 2 && zero == sixteen, "{logs:?} {reports:?}");
}
