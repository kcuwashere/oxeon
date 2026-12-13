//! Plugins' commands (docs/editor/API.md, "Commands and the command line"):
//! a plugin registers a command with `command.register`, its handler a
//! public function of the plugin, which the command line and other
//! plugins (`command.run`) run, as the plugin that registered it.

use std::path::{Path, PathBuf};

use bevy_app::App;
use bevy_ecs::message::{Message, Messages};
use oxeon::{ModLog, ModReport};
use oxeon_editor::{ApiError, Editor};
use oxeon_editor_app::Core;
use serde_json::{Value, json};

fn folder(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("commands-{name}"));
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

/// A plugin whose `Startup` system runs `register`, with `rest` (its
/// handlers, and more systems) beside it, and `update` as an `Update`
/// system if given.
fn source(register: &str, rest: &str, update: bool) -> String {
    let update = if update {
        "\n    app.add_systems(Update, tick);"
    } else {
        ""
    };
    format!(
        "use bevy::prelude::*;\nuse editor::Json;\nuse editor::command::{{self, Arg}};\n\nfn register() {{\n{register}\n}}\n\n{rest}\n\npub fn plugin(app: &mut App) {{\n    app.add_systems(Startup, register);{update}\n}}\n"
    )
}

/// Logs the outcome of a call returning `Result<_, Error>`: `<what> ok`
/// or `<what> <code>`.
fn logs(what: &str, call: &str) -> String {
    format!(
        "    match {call} {{\n        Ok(_) => info!(\"{what} ok\"),\n        Err(e) => info!(\"{what} {{}}\", e.code),\n    }}"
    )
}

/// The app, started and run `frames` frames: what the plugins logged and
/// the reports.
fn start(editor: Editor, frames: usize) -> (App, Vec<(String, String)>, Vec<ModReport>) {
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
    (app, logs, reports)
}

fn drain<M: Message + Clone>(app: &mut App) -> Vec<M> {
    app.world_mut()
        .resource_mut::<Messages<M>>()
        .drain()
        .collect()
}

/// Runs `line` as the user, on the command line.
fn line(app: &mut App, line: &str) -> Result<Value, ApiError> {
    app.world_mut().resource_mut::<Core>().editor.run_line(line)
}

fn logged(logs: &[(String, String)], name: &str, text: &str) -> usize {
    logs.iter().filter(|(n, t)| n == name && t == text).count()
}

/// A handler that replies with `"ok <entries>"` of the edit log (needs
/// `read`), or fails with the error it got.
const LOG_HANDLER: &str = "pub fn log_len() {\n    let _ = match editor::log::list() {\n        Ok(v) => command::reply(Json::Str(format!(\"ok {}\", v.get(\"entries\").map(|e| e.len()).unwrap_or(0)))),\n        Err(e) => command::fail(&e.code, &e.message),\n    };\n}\n";

/// A plugin's command runs from the command line, by its full name or its
/// name alone, with its arguments; `command.list` lists it.
#[test]
fn a_plugins_command_runs_from_the_command_line() {
    let root = folder("line");
    let mut editor = Editor::with_config(root.join("config"));
    let register = logs(
        "greet",
        "command::register(\"greet\", \"Greets someone.\", vec![Arg::new(\"who\", \"string\"), Arg::new(\"times\", \"integer\").optional()], \"greet\")",
    );
    let handler = "pub fn greet() {\n    let args = command::args().unwrap();\n    let who = args.at(0).unwrap().as_str().unwrap().to_string();\n    let times = match args.at(1) {\n        Some(n) => n.as_u64().unwrap(),\n        None => 1,\n    };\n    command::reply(Json::Str(format!(\"hello, {} x{}\", who, times))).unwrap();\n}\n";
    plugin(
        &mut editor,
        &root,
        "hello",
        "",
        "",
        &source(&register, handler, false),
    );

    let (mut app, logs, reports) = start(editor, 2);
    assert_eq!(
        logged(&logs, "hello", "greet ok"),
        1,
        "{logs:?} {reports:?}"
    );
    assert_eq!(line(&mut app, ":greet world"), Ok(json!("hello, world x1")));
    assert_eq!(
        line(&mut app, ":hello.greet \"big world\" 3"),
        Ok(json!("hello, big world x3"))
    );
    assert_eq!(line(&mut app, ":greet").unwrap_err().code, "bad_argument");
    let list = line(&mut app, ":help").unwrap();
    assert!(list.to_string().contains("hello.greet"), "{list}");
    // Many times, past the plugin's 64 calls a frame: each run is the
    // user's, and the handler's two calls count as the plugin's.
    let mut refused = None;
    for i in 0..40 {
        if let Err(e) = line(&mut app, ":greet again") {
            refused = Some((i, e.code));
            break;
        }
    }
    assert_eq!(refused.map(|(_, c)| c).as_deref(), Some("command_failed"));
    app.update();
    assert_eq!(line(&mut app, ":greet world"), Ok(json!("hello, world x1")));
}

/// A plugin's command runs with its own plugin's grants: from the command
/// line, as that plugin; from another plugin, with only what both have.
#[test]
fn a_plugins_command_has_its_plugins_grants() {
    let root = folder("grants");
    let mut editor = Editor::with_config(root.join("config"));
    let register = logs(
        "register",
        "command::register(\"log\", \"The log's length.\", Vec::new(), \"log_len\")",
    );
    let run = |other: &str| {
        format!(
            "{LOG_HANDLER}\nfn tick() {{\n{}\n}}\n",
            logs(other, &format!("command::run(\"{other}\")"))
        )
    };
    plugin(
        &mut editor,
        &root,
        "reader",
        "\"read\"",
        "read",
        &source(&register, &run("blind.log"), true),
    );
    plugin(
        &mut editor,
        &root,
        "blind",
        "",
        "",
        &source(&register, &run("reader.log"), true),
    );

    let (mut app, logs, reports) = start(editor, 3);
    assert_eq!(line(&mut app, ":reader.log"), Ok(json!("ok 0")));
    let refused = line(&mut app, ":blind.log").unwrap_err();
    assert_eq!(refused.code, "not_granted", "{refused}");
    assert!(refused.message.contains("`blind`"), "{refused}");
    // blind running reader's command: reader's code, with blind's grants
    // too, so refused; reader running blind's: blind's grants.
    assert!(
        logged(&logs, "blind", "reader.log not_granted") >= 2,
        "{logs:?} {reports:?}"
    );
    assert!(
        logged(&logs, "reader", "blind.log not_granted") >= 2,
        "{logs:?}"
    );
    assert_eq!(logged(&logs, "blind", "reader.log ok"), 0, "{logs:?}");
}

/// Names: a plugin registers in its own namespace only, never `core`'s, a
/// name another plugin has is `taken` (its own again replaces it), a name
/// alone the core has stays the core's, and a handler must be a function
/// the plugin has. The user registers no handler by name.
#[test]
fn command_names_dont_clash() {
    let root = folder("names");
    let mut editor = Editor::with_config(root.join("config"));
    let tries = [
        ("own", "greet", "greet"),
        ("again", "greet", "greet"),
        ("other", "b.greet", "greet"),
        ("core", "core.get", "greet"),
        ("core_new", "core.mine", "greet"),
        ("get", "get", "greet"),
        ("missing", "nope", "no_such_fn"),
        ("bad", "Bad-Name", "greet"),
    ];
    let register = tries
        .iter()
        .map(|(what, name, handler)| {
            logs(
                what,
                &format!("command::register(\"{name}\", \"\", Vec::new(), \"{handler}\")"),
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    let reply = |text: &str| {
        format!(
            "pub fn greet() {{\n    command::reply(Json::Str(\"{text}\".to_string())).unwrap();\n}}\n"
        )
    };
    plugin(
        &mut editor,
        &root,
        "a",
        "",
        "",
        &source(&register, &reply("a"), false),
    );
    let register_b = logs(
        "own",
        "command::register(\"greet\", \"\", Vec::new(), \"greet\")",
    );
    plugin(
        &mut editor,
        &root,
        "b",
        "",
        "",
        &source(&register_b, &reply("b"), false),
    );

    let (mut app, logs, reports) = start(editor, 2);
    let codes: Vec<&str> = logs
        .iter()
        .filter(|(n, _)| n == "a")
        .map(|(_, t)| t.as_str())
        .collect();
    assert_eq!(
        codes,
        [
            "own ok",
            "again ok",
            "other bad_name",
            "core bad_name",
            "core_new bad_name",
            "get ok",
            "missing bad_handler",
            "bad bad_name",
        ],
        "{reports:?}"
    );
    assert_eq!(logged(&logs, "b", "own ok"), 1, "{logs:?}");
    assert_eq!(line(&mut app, ":a.greet"), Ok(json!("a")));
    assert_eq!(line(&mut app, ":b.greet"), Ok(json!("b")));
    assert_eq!(
        line(&mut app, ":greet").unwrap_err().code,
        "ambiguous_command"
    );
    // `get` alone is the core's, whatever plugins add.
    assert_eq!(line(&mut app, ":get 1v0").unwrap_err().code, "no_session");
    let user = app
        .world_mut()
        .resource_mut::<Core>()
        .editor
        .call_json(json!({ "call": "command.register", "spec": { "name": "x.y", "summary": "", "args": [] }, "handler": "f" }))
        .unwrap_err();
    assert_eq!(user.code, "bad_call", "{user}");
}

/// A command running itself, or a chain of commands back to a plugin whose
/// code is waiting for it, is refused (`reentered`): re-entry never
/// deadlocks or recurses.
#[test]
fn reentry_is_refused() {
    let root = folder("reentry");
    let mut editor = Editor::with_config(root.join("config"));
    // Runs `line`: replies with its value, or the error's code.
    let handler = |line: &str| {
        format!(
            "pub fn go() {{\n    let value = match command::run(\"{line}\") {{\n        Ok(v) => v,\n        Err(e) => Json::Str(e.code),\n    }};\n    command::reply(value).unwrap();\n}}\n"
        )
    };
    let register = logs(
        "register",
        "command::register(\"go\", \"\", Vec::new(), \"go\")",
    );
    plugin(
        &mut editor,
        &root,
        "self_call",
        "",
        "",
        &source(&register, &handler("self_call.go"), false),
    );
    plugin(
        &mut editor,
        &root,
        "ping",
        "",
        "",
        &source(&register, &handler("pong.go"), false),
    );
    plugin(
        &mut editor,
        &root,
        "pong",
        "",
        "",
        &source(&register, &handler("ping.go"), false),
    );

    let (mut app, logs, reports) = start(editor, 2);
    assert_eq!(
        logged(&logs, "pong", "register ok"),
        1,
        "{logs:?} {reports:?}"
    );
    assert_eq!(line(&mut app, ":self_call.go"), Ok(json!("reentered")));
    assert_eq!(line(&mut app, ":ping.go"), Ok(json!("reentered")));
    assert_eq!(line(&mut app, ":pong.go"), Ok(json!("reentered")));
}

/// A handler that fails (panics, runs out of fuel) fails the command with
/// `command_failed`; the plugin and the editor run on.
#[test]
fn a_failing_handler_fails_the_command() {
    let root = folder("fails");
    let mut editor = Editor::with_config(root.join("config"));
    let register = format!(
        "{}\n{}\n{}",
        logs(
            "boom",
            "command::register(\"boom\", \"\", Vec::new(), \"boom\")"
        ),
        logs(
            "spin",
            "command::register(\"spin\", \"\", Vec::new(), \"spin\")"
        ),
        logs(
            "fine",
            "command::register(\"fine\", \"\", Vec::new(), \"fine\")"
        )
    );
    let rest = "pub fn boom() {\n    panic!(\"no luck\");\n}\n\npub fn spin() {\n    let mut n: u64 = 0;\n    loop {\n        n = n.wrapping_add(1);\n    }\n}\n\npub fn fine() {\n    command::reply(Json::Str(\"fine\".to_string())).unwrap();\n}\n";
    plugin(
        &mut editor,
        &root,
        "broken",
        "",
        "",
        &source(&register, rest, false),
    );
    // Runs `broken.boom` from its handler: the trap is in a nested one.
    let go = "pub fn go() {\n    let value = match command::run(\"broken.boom\") {\n        Ok(v) => v,\n        Err(e) => Json::Str(e.code),\n    };\n    command::reply(value).unwrap();\n}\n";
    plugin(
        &mut editor,
        &root,
        "caller",
        "",
        "",
        &source(
            &logs("go", "command::register(\"go\", \"\", Vec::new(), \"go\")"),
            go,
            false,
        ),
    );

    let (mut app, logs, reports) = start(editor, 2);
    assert_eq!(
        logged(&logs, "broken", "boom ok"),
        1,
        "{logs:?} {reports:?}"
    );
    let boom = line(&mut app, ":boom").unwrap_err();
    assert_eq!(boom.code, "command_failed");
    assert!(boom.message.contains("no luck"), "{boom}");
    let spin = line(&mut app, ":spin").unwrap_err();
    assert_eq!(spin.code, "command_failed", "{spin}");
    app.update();
    assert_eq!(line(&mut app, ":boom").unwrap_err().code, "command_failed");
    // After a trap in a nested handler, the core is back (its plugins
    // listed from its configuration folder) and commands run on.
    for _ in 0..2 {
        assert_eq!(line(&mut app, ":caller.go"), Ok(json!("command_failed")));
        assert_eq!(line(&mut app, ":fine"), Ok(json!("fine")));
    }
    let installed = line(&mut app, ":plugins").unwrap();
    assert_eq!(installed.as_array().map(Vec::len), Some(2), "{installed}");
}
