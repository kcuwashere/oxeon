//! Plugins with the machine's grants (docs/EDITOR.md, "Grants"): one
//! approved `fs` reads and writes its folders, and only those (never
//! `Plugins.lock`), and still makes the editor's calls; the same plugin
//! without the approval doesn't compile, as every mod is refused the
//! operating system.

// Helpers only the Unix tests (children, process groups) use.
#![cfg_attr(not(unix), allow(dead_code, unused_imports))]

use std::path::{Path, PathBuf};

use bevy_app::App;
use bevy_ecs::change_detection::DetectChangesMut;
use bevy_ecs::message::{Message, Messages};
use oxeon::{ModLog, ModReport};
use oxeon_editor::{Editor, PLUGINS_LOCK};
use oxeon_editor_app::PluginRefused;

fn folder(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("machine-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Each frame: reads `data/in.txt`, writes `out/seen.txt`, and tries to
/// write `data/x.txt`, `out/../data/y.txt`, the lockfile and an absolute
/// path, logging what happened; and lists the sessions through the editor.
const FILES: &str = r#"use bevy::prelude::*;

fn said<T>(what: &str, result: std::io::Result<T>) {
    match result {
        Ok(_) => info!("{what}: ok"),
        Err(_) => info!("{what}: refused"),
    }
}

fn tick() {
    match std::fs::read_to_string("data/in.txt") {
        Ok(text) => info!("read {}", text),
        Err(e) => info!("read failed: {}", e),
    }
    said("write out", std::fs::write("out/seen.txt", "seen"));
    said("write data", std::fs::write("data/x.txt", "x"));
    said("write up", std::fs::write("out/../data/y.txt", "y"));
    said("write lock", std::fs::write("../config/Plugins.lock", "x"));
    said("read lock", std::fs::read_to_string("../config/Plugins.lock"));
    said("write absolute", std::fs::write("/tmp/oxeon-machine-test.txt", "x"));
    match editor::session::list() {
        Ok(_) => info!("editor: ok"),
        Err(_) => info!("editor: refused"),
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Update, tick);
}
"#;

fn write_plugin(root: &Path) -> PathBuf {
    let dir = root.join("files");
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::create_dir_all(dir.join("data")).unwrap();
    std::fs::create_dir_all(dir.join("out")).unwrap();
    std::fs::write(dir.join("data/in.txt"), "hello").unwrap();
    std::fs::write(
        dir.join("Oxeon.toml"),
        "[package]\nname = \"files\"\nkind = \"mod\"\n\n[editor]\napi = 0\n\n[sandbox]\neditor = [\"read\"]\nfs = { read = [\"data\"], write = [\"out\"] }\n",
    )
    .unwrap();
    std::fs::write(dir.join("src/lib.ox"), FILES).unwrap();
    dir
}

fn drain<M: Message + Clone>(app: &mut App) -> Vec<M> {
    app.world_mut()
        .resource_mut::<Messages<M>>()
        .drain()
        .collect()
}

/// The app around `editor` for `frames` frames: what was refused,
/// reported and logged.
fn run(editor: Editor, frames: usize) -> (Vec<PluginRefused>, Vec<ModReport>, Vec<String>) {
    let mut app = oxeon_editor_app::app(editor);
    app.finish();
    app.cleanup();
    let (mut refused, mut reports, mut logs) = (Vec::new(), Vec::new(), Vec::new());
    for _ in 0..frames {
        app.update();
        refused.extend(drain::<PluginRefused>(&mut app));
        reports.extend(drain::<ModReport>(&mut app));
        logs.extend(drain::<ModLog>(&mut app).into_iter().map(|l| l.text));
    }
    (refused, reports, logs)
}

/// [`run`] until every one of `lines` was logged (or 30 s): a plugin's
/// call waiting on a child ends in a later frame than it started.
fn run_until(editor: Editor, lines: &[&str]) -> (Vec<PluginRefused>, Vec<ModReport>, Vec<String>) {
    let mut app = oxeon_editor_app::app(editor);
    app.finish();
    app.cleanup();
    let (mut refused, mut reports, mut logs) = (Vec::new(), Vec::new(), Vec::new());
    let started = std::time::Instant::now();
    while started.elapsed() < std::time::Duration::from_secs(30)
        && !lines
            .iter()
            .all(|line| logs.iter().any(|l: &String| l == line))
    {
        app.update();
        refused.extend(drain::<PluginRefused>(&mut app));
        reports.extend(drain::<ModReport>(&mut app));
        logs.extend(drain::<ModLog>(&mut app).into_iter().map(|l| l.text));
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    (refused, reports, logs)
}

#[test]
fn a_plugin_granted_fs_reaches_its_folders_only() {
    let root = folder("fs");
    let dir = write_plugin(&root);
    let config = root.join("config");
    let mut editor = Editor::with_config(&config);
    editor
        .run_line(&format!(":install \"{}\" read fs", dir.display()))
        .unwrap();
    let lock = std::fs::read_to_string(config.join(PLUGINS_LOCK)).unwrap();

    let expected = [
        "read hello",
        "write out: ok",
        "write data: refused",
        "write up: refused",
        "write lock: refused",
        "read lock: refused",
        "write absolute: refused",
        "editor: ok",
    ];
    // (By the clock: a file call may end a frame later on a loaded machine.)
    let (refused, reports, logs) = run_until(editor, &expected);
    assert!(refused.is_empty(), "{refused:?}");
    assert!(
        reports
            .iter()
            .any(|r| matches!(r, ModReport::Loaded { name, .. } if name == "files")),
        "{reports:?}"
    );
    for line in expected {
        assert!(logs.iter().any(|l| l == line), "{line}: {logs:?}");
    }
    // ("write out: ok" above is a write that ended. The plugin writes the
    // file again each frame, and when the app ends its last write may
    // still be queued on the plugin's file runtime, dropped with it: the
    // file made again but empty, as a process stopped between its open
    // and its write leaves it.)
    let seen = std::fs::read_to_string(dir.join("out/seen.txt")).unwrap();
    assert!(seen == "seen" || seen.is_empty(), "{seen:?}");
    assert!(!dir.join("data/x.txt").exists());
    assert!(!dir.join("data/y.txt").exists());
    assert_eq!(
        std::fs::read_to_string(config.join(PLUGINS_LOCK)).unwrap(),
        lock
    );
}

/// Installed without approving `fs`, the plugin is a mod like any other:
/// naming `std::fs` doesn't compile, and nothing is written.
#[test]
fn a_plugin_not_granted_fs_is_refused_it() {
    let root = folder("no-fs");
    let dir = write_plugin(&root);
    let mut editor = Editor::with_config(root.join("config"));
    editor
        .run_line(&format!(":install \"{}\" read", dir.display()))
        .unwrap();

    let (_, reports, logs) = run(editor, 4);
    let errors = reports
        .iter()
        .find_map(|r| match r {
            ModReport::CompileFailed { name, errors, .. } if name == "files" => Some(errors),
            _ => None,
        })
        .unwrap_or_else(|| panic!("{reports:?}"));
    assert!(
        errors
            .iter()
            .any(|e| e.contains("`std::fs` isn't available to mods")),
        "{errors:?}"
    );
    assert!(logs.is_empty(), "{logs:?}");
    assert!(!dir.join("out/seen.txt").exists());
}

/// A plugin approved `net` and `process` connects where it lists and runs
/// the programs it lists, and nothing else.
#[test]
fn a_plugin_granted_net_and_process_reaches_what_it_lists() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    listener.set_nonblocking(true).unwrap();
    let root = folder("net-process");
    let dir = root.join("reach");
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(
        dir.join("Oxeon.toml"),
        format!(
            "[package]\nname = \"reach\"\nkind = \"mod\"\n\n[editor]\napi = 0\n\n[sandbox]\nnet = {{ connect = [\"127.0.0.1:{port}\"] }}\nprocess = [\"git\"]\n"
        ),
    )
    .unwrap();
    std::fs::write(
        dir.join("src/lib.ox"),
        format!(
            r#"use bevy::prelude::*;
use std::io::Write;

fn tick() {{
    match std::net::TcpStream::connect("127.0.0.1:{port}") {{
        Ok(mut stream) => {{
            let _ = stream.write_all(b"hi");
            info!("connect: ok");
        }}
        Err(_) => info!("connect: refused"),
    }}
    match std::net::TcpStream::connect("127.0.0.1:1") {{
        Ok(_) => info!("other: ok"),
        Err(_) => info!("other: refused"),
    }}
    match std::process::Command::new("git").arg("--version").output() {{
        Ok(out) => info!("git: {{}}", String::from_utf8_lossy(&out.stdout).starts_with("git version")),
        Err(e) => info!("git: {{}}", e),
    }}
    match std::process::Command::new("sh").arg("-c").arg("true").status() {{
        Ok(_) => info!("sh: ok"),
        Err(_) => info!("sh: refused"),
    }}
}}

pub fn plugin(app: &mut App) {{
    app.add_systems(Update, tick);
}}
"#
        ),
    )
    .unwrap();
    let mut editor = Editor::with_config(root.join("config"));
    editor
        .run_line(&format!(":install \"{}\" net process", dir.display()))
        .unwrap();

    let lines = ["connect: ok", "other: refused", "git: true", "sh: refused"];
    let (refused, reports, logs) = run_until(editor, &lines);
    assert!(refused.is_empty(), "{refused:?}");
    for line in lines {
        assert!(
            logs.iter().any(|l| l == line),
            "{line}: {reports:?} {logs:?}"
        );
    }
    let (mut stream, _) = listener.accept().unwrap();
    stream.set_nonblocking(false).unwrap();
    let mut got = [0u8; 2];
    std::io::Read::read_exact(&mut stream, &mut got).unwrap();
    assert_eq!(&got, b"hi");
}

/// The app around `editor`, its first frames run: the caller runs more
/// with [`frames`].
fn started(editor: Editor) -> App {
    let mut app = oxeon_editor_app::app(editor);
    app.finish();
    app.cleanup();
    app
}

/// Runs `n` more frames: what was reported and logged (with the mod's
/// name).
fn frames(app: &mut App, n: usize) -> (Vec<ModReport>, Vec<(String, String)>) {
    let (mut reports, mut logs) = (Vec::new(), Vec::new());
    for _ in 0..n {
        app.update();
        reports.extend(drain::<ModReport>(app));
        logs.extend(drain::<ModLog>(app).into_iter().map(|l| (l.name, l.text)));
    }
    (reports, logs)
}

/// A link the plugin's folder gets while it runs, in a folder it may
/// write, leading out of the plugin's folder, reaches nothing: the
/// runtime's folders don't follow links out of them.
#[cfg(unix)]
#[test]
fn a_link_made_at_runtime_in_a_writable_folder_leads_nowhere() {
    let root = folder("runtime-link");
    let dir = root.join("linked");
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::create_dir_all(dir.join("out")).unwrap();
    let outside = root.join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("secret.txt"), "secret").unwrap();
    std::fs::write(
        dir.join("Oxeon.toml"),
        "[package]\nname = \"linked\"\nkind = \"mod\"\n\n[editor]\napi = 0\n\n[sandbox]\nfs = { write = [\"out\"] }\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("src/lib.ox"),
        r#"use bevy::prelude::*;

fn said<T>(what: &str, result: std::io::Result<T>) {
    match result {
        Ok(_) => info!("{what}: ok"),
        Err(_) => info!("{what}: refused"),
    }
}

fn tick() {
    said("own", std::fs::write("out/own.txt", "x"));
    said("folder read", std::fs::read_to_string("out/escape/secret.txt"));
    said("folder write", std::fs::write("out/escape/new.txt", "x"));
    said("file read", std::fs::read_to_string("out/secret"));
    said("file write", std::fs::write("out/secret", "changed"));
}

pub fn plugin(app: &mut App) {
    app.add_systems(Update, tick);
}
"#,
    )
    .unwrap();
    let mut editor = Editor::with_config(root.join("config"));
    editor
        .run_line(&format!(":install \"{}\" fs", dir.display()))
        .unwrap();
    let mut app = started(editor);
    // Until a call has run to its end (its logs come then), by the clock:
    // loading may take a few frames on a loaded machine.
    let (mut reports, mut logs) = (Vec::new(), Vec::new());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while !logs
        .iter()
        .any(|(_, l): &(String, String)| l == "file write: ok")
    {
        assert!(std::time::Instant::now() < deadline, "{reports:?} {logs:?}");
        let (r, l) = frames(&mut app, 1);
        reports.extend(r);
        logs.extend(l);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(
        reports
            .iter()
            .any(|r| matches!(r, ModReport::Loaded { name, .. } if name == "linked")),
        "{reports:?}"
    );
    assert!(logs.iter().any(|(_, l)| l == "own: ok"), "{logs:?}");
    // Made while it runs (`out/secret` was a file of the plugin's).
    std::fs::remove_file(dir.join("out/secret")).unwrap();
    std::os::unix::fs::symlink(&outside, dir.join("out/escape")).unwrap();
    std::os::unix::fs::symlink(outside.join("secret.txt"), dir.join("out/secret")).unwrap();
    let mut logs = Vec::new();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while !logs
        .iter()
        .any(|(_, l): &(String, String)| l == "file write: refused")
    {
        assert!(std::time::Instant::now() < deadline, "{logs:?}");
        logs.extend(frames(&mut app, 1).1);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    for line in [
        "folder read: refused",
        "folder write: refused",
        "file read: refused",
        "file write: refused",
    ] {
        assert!(logs.iter().any(|(_, l)| l == line), "{line}: {logs:?}");
        assert!(
            !logs
                .iter()
                .any(|(_, l)| *l == line.replace("refused", "ok")),
            "{line}: {logs:?}"
        );
    }
    assert!(!outside.join("new.txt").exists());
    assert_eq!(
        std::fs::read_to_string(outside.join("secret.txt")).unwrap(),
        "secret"
    );
}

/// A plugin listening on this machine never gets the editor's port, and a
/// program it runs starts in the plugin's folder, its input not the
/// editor's.
#[cfg(unix)]
#[test]
fn a_plugin_is_kept_off_the_editors_port_and_its_children_in_its_folder() {
    let root = folder("bounds");
    let dir = root.join("bounded");
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(
        dir.join("Oxeon.toml"),
        "[package]\nname = \"bounded\"\nkind = \"mod\"\n\n[editor]\napi = 0\n\n[sandbox]\nnet = { listen = [\"127.0.0.1:*\"] }\nprocess = [\"sh\"]\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("src/lib.ox"),
        r#"use bevy::prelude::*;

fn tick() {
    match std::net::TcpListener::bind("127.0.0.1:15702") {
        Ok(_) => info!("editor port: ok"),
        Err(e) => info!("editor port: {:?}", e.kind()),
    }
    match std::net::TcpListener::bind("127.0.0.1:0") {
        Ok(_) => info!("any port: ok"),
        Err(e) => info!("any port: {:?}", e.kind()),
    }
    match std::process::Command::new("sh").arg("-c").arg("pwd; cat; echo done").output() {
        Ok(out) => info!("child: {}", String::from_utf8_lossy(&out.stdout).trim()),
        Err(e) => info!("child: {}", e),
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Update, tick);
}
"#,
    )
    .unwrap();
    let mut editor = Editor::with_config(root.join("config"));
    editor
        .run_line(&format!(":install \"{}\" net process", dir.display()))
        .unwrap();
    let real = std::fs::canonicalize(&dir).unwrap();
    let lines = [
        "editor port: PermissionDenied".to_owned(),
        "any port: ok".to_owned(),
        format!("child: {}\ndone", real.display()),
    ];
    let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
    let (_, reports, logs) = run_until(editor, &lines);
    for line in lines {
        assert!(
            logs.iter().any(|l| l == line),
            "{line}: {reports:?} {logs:?}"
        );
    }
}

/// A plugin's listener and the editor's sessions never share a port: the
/// editor won't attach to a port the plugin listens on (it would send the
/// plugin the token), and the plugin can't listen on a session's.
#[test]
fn a_plugin_never_listens_on_a_sessions_port() {
    let free = || {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let (mine, theirs) = (free(), free());
    let root = folder("session-ports");
    let dir = root.join("listener");
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(
        dir.join("Oxeon.toml"),
        "[package]\nname = \"listener\"\nkind = \"mod\"\n\n[editor]\napi = 0\n\n[sandbox]\nnet = { listen = [\"127.0.0.1:*\"] }\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("src/lib.ox"),
        format!(
            r#"use bevy::prelude::*;

fn tick() {{
    match std::net::TcpListener::bind("127.0.0.1:{mine}") {{
        Ok(l) => {{
            info!("mine: ok");
            std::mem::forget(l);
        }}
        Err(e) => info!("mine: {{:?}}", e.kind()),
    }}
    match std::net::TcpListener::bind("127.0.0.1:{theirs}") {{
        Ok(_) => info!("theirs: ok"),
        Err(e) => info!("theirs: {{:?}}", e.kind()),
    }}
}}

pub fn plugin(app: &mut App) {{
    app.add_systems(Update, tick);
}}
"#
        ),
    )
    .unwrap();
    let mut editor = Editor::with_config(root.join("config"));
    editor
        .run_line(&format!(":install \"{}\" net", dir.display()))
        .unwrap();
    // A session attaching to `theirs` (held as `:attach` holds it).
    let _session = editor.ports().hold_session(theirs).unwrap();
    let mut app = started(editor);
    let (reports, logs) = frames(&mut app, 2);
    for line in ["mine: ok", "theirs: PermissionDenied"] {
        assert!(
            logs.iter().any(|(_, l)| l == line),
            "{line}: {reports:?} {logs:?}"
        );
    }
    let error = app
        .world_mut()
        .resource_mut::<oxeon_editor_app::Core>()
        .editor
        .run_line(&format!(":attach 127.0.0.1:{mine} token"))
        .unwrap_err();
    assert_eq!(error.code, "plugin_port", "{error}");
}

/// The machine's grants go to the plugin's own source only: the same
/// module loaded as any other mod (as a game's mods are) reaches none of
/// the machine, and is refused.
#[test]
fn machine_grants_never_reach_another_mod() {
    let root = folder("only-plugin");
    let dir = write_plugin(&root);
    let mut editor = Editor::with_config(root.join("config"));
    editor
        .run_line(&format!(":install \"{}\" read fs", dir.display()))
        .unwrap();
    let mut app = started(editor);
    let (reports, logs) = frames(&mut app, 2);
    assert!(
        reports
            .iter()
            .any(|r| matches!(r, ModReport::Loaded { name, .. } if name == "files")),
        "{reports:?}"
    );
    assert!(logs.iter().any(|(_, l)| l == "write out: ok"), "{logs:?}");
    let world = app.world_mut();
    let module = world
        .resource::<bevy_asset::Assets<oxeon::OxeonSource>>()
        .iter()
        .find(|(_, s)| s.name.as_deref() == Some("files"))
        .and_then(|(_, s)| s.module.clone())
        .expect("the plugin's module");
    let handle = world
        .resource_mut::<bevy_asset::Assets<oxeon::OxeonSource>>()
        .add(oxeon::OxeonSource {
            source: String::new(),
            module: Some(module),
            name: Some("game-mod".to_owned()),
            shared: Vec::new(),
        });
    world.spawn(oxeon::OxeonMod(handle));
    std::fs::remove_file(dir.join("out/seen.txt")).unwrap();
    let (reports, logs) = frames(&mut app, 3);
    assert!(
        !reports
            .iter()
            .any(|r| matches!(r, ModReport::Loaded { name, .. } if name == "game-mod")),
        "{reports:?}"
    );
    let refused = reports.iter().find_map(|r| match r {
        ModReport::CompileFailed { name, errors, .. } if name == "game-mod" => Some(errors),
        _ => None,
    });
    assert!(
        refused.is_some_and(|e| e[0].contains("reaches the operating system")),
        "{reports:?}"
    );
    assert!(!logs.iter().any(|(name, _)| name == "game-mod"), "{logs:?}");
    // The plugin itself goes on.
    assert!(
        logs.iter()
            .any(|(name, l)| name == "files" && l == "write out: ok"),
        "{logs:?}"
    );
}

/// With `no_plugins` (`oxeon-editor --no-plugins`), no plugin is built or
/// run, and the command line works.
#[test]
fn no_plugins_starts_without_any() {
    let root = folder("no-plugins");
    let dir = write_plugin(&root);
    let mut editor = Editor::with_config(root.join("config"));
    editor
        .run_line(&format!(":install \"{}\" read fs", dir.display()))
        .unwrap();
    let mut app = oxeon_editor_app::app(editor);
    app.insert_resource(oxeon_editor_app::PluginBuild {
        no_plugins: true,
        ..Default::default()
    });
    app.finish();
    app.cleanup();
    let (reports, logs) = frames(&mut app, 3);
    assert!(reports.is_empty(), "{reports:?}");
    assert!(logs.is_empty(), "{logs:?}");
    assert!(!dir.join("out/seen.txt").exists());
    let plugins = app
        .world_mut()
        .resource_mut::<oxeon_editor_app::Core>()
        .editor
        .run_line(":plugins")
        .unwrap();
    assert!(plugins.to_string().contains("\"files\""), "{plugins}");
}

/// A program a plugin starts and keeps (its `Child` forgotten, so its
/// handle stays open) ends with what it started once the plugin goes:
/// uninstalled, or the editor ending (the app dropped).
#[cfg(target_os = "linux")]
#[test]
fn a_plugins_children_end_with_it() {
    let root = folder("children");
    let dir = root.join("keeper");
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(
        dir.join("Oxeon.toml"),
        "[package]\nname = \"keeper\"\nkind = \"mod\"\n\n[editor]\napi = 0\n\n[sandbox]\nprocess = [\"sh\"]\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("src/lib.ox"),
        r#"use bevy::prelude::*;

fn start() {
    let script = "echo $$ > child; sleep 30 & echo $! > grandchild; exec sleep 30";
    match std::process::Command::new("sh").arg("-c").arg(script).spawn() {
        Ok(child) => {
            std::mem::forget(child);
            info!("started");
        }
        Err(e) => info!("not started: {}", e),
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, start);
}
"#,
    )
    .unwrap();
    let pids = |dir: &Path| -> [u32; 2] {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        ["child", "grandchild"].map(|file| {
            loop {
                if let Ok(text) = std::fs::read_to_string(dir.join(file))
                    && let Ok(pid) = text.trim().parse()
                {
                    break pid;
                }
                assert!(std::time::Instant::now() < deadline, "no {file}");
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        })
    };
    // Running: not gone, nor ended and not yet reaped by whoever adopted it.
    let runs = |pid: u32| {
        std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| {
            !stat
                .rsplit_once(") ")
                .is_some_and(|(_, s)| s.starts_with('Z'))
        })
    };
    let gone = |pids: [u32; 2]| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        for pid in pids {
            while runs(pid) {
                assert!(std::time::Instant::now() < deadline, "{pid} still runs");
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        }
    };
    let spawned = |app: &mut App| {
        let _ = std::fs::remove_file(dir.join("child"));
        let _ = std::fs::remove_file(dir.join("grandchild"));
        let (reports, logs) = frames(app, 2);
        assert!(
            logs.iter().any(|(_, l)| l == "started"),
            "{reports:?} {logs:?}"
        );
        let pids = pids(&dir);
        assert!(pids.iter().all(|&p| runs(p)), "{pids:?}");
        pids
    };
    let editor = |config: &str| {
        let mut editor = Editor::with_config(root.join(config));
        editor
            .run_line(&format!(":install \"{}\" process", dir.display()))
            .unwrap();
        editor
    };

    // Uninstalled.
    let mut app = started(editor("config"));
    let first = spawned(&mut app);
    app.world_mut()
        .resource_mut::<oxeon_editor_app::Core>()
        .editor
        .run_line(":uninstall keeper")
        .unwrap();
    frames(&mut app, 3);
    gone(first);
    drop(app);

    // The editor ending.
    let mut app = started(editor("config-2"));
    let second = spawned(&mut app);
    drop(app);
    gone(second);
}

/// Installs the plugin `name` granted `process` (`programs`), with
/// `source` as its `src/lib.ox`: its folder.
fn waiter(root: &Path, name: &str, programs: &str, source: &str) -> PathBuf {
    let dir = root.join(name);
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(
        dir.join("Oxeon.toml"),
        format!(
            "[package]\nname = \"{name}\"\nkind = \"mod\"\n\n[editor]\napi = 0\n\n[sandbox]\nprocess = [{programs}]\n"
        ),
    )
    .unwrap();
    std::fs::write(dir.join("src/lib.ox"), source).unwrap();
    dir
}

/// The editor with the plugin in `dir` installed, granted `process`.
fn with_waiter(root: &Path, dir: &Path) -> Editor {
    let mut editor = Editor::with_config(root.join("config"));
    editor
        .run_line(&format!(":install \"{}\" process", dir.display()))
        .unwrap();
    editor
}

/// What frames ran while a plugin waited: each one's time, from the frame
/// that logged `from` to the one that logged `to` (at most `max`), and
/// what was reported and logged.
struct Waited {
    frames: Vec<std::time::Duration>,
    reports: Vec<ModReport>,
    logs: Vec<(String, String)>,
}

fn wait_between(app: &mut App, from: &str, to: &str, max: std::time::Duration) -> Waited {
    let (mut reports, mut logs, mut frames) = (Vec::new(), Vec::new(), Vec::new());
    let started = std::time::Instant::now();
    // (`from` empty: already waiting.)
    let mut waiting = from.is_empty();
    while started.elapsed() < max {
        let start = std::time::Instant::now();
        let (r, l) = self::frames(app, 1);
        let took = start.elapsed();
        let (began, ended) = (
            l.iter().any(|(_, t)| t == from),
            l.iter().any(|(_, t)| t.starts_with(to)),
        );
        reports.extend(r);
        logs.extend(l);
        if waiting || began {
            frames.push(took);
        }
        waiting |= began;
        if waiting && ended {
            break;
        }
        // (A frame or so a hundredth of a second, as an editor's are.)
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    Waited {
        frames,
        reports,
        logs,
    }
}

/// A frame far below the plugin's wait (2 s and more), with room for a
/// slow machine: the wait didn't hold it.
const QUICK: std::time::Duration = std::time::Duration::from_secs(1);

/// A plugin's wait for a child (`Command::status`) waits on the plugin's
/// machine thread: its call is suspended and polled each frame, and the
/// editor's frames go on meanwhile. Its other systems don't run until the
/// call ends. As in rustc's build, the call then goes on with the
/// child's status (`child: true`).
#[cfg(unix)]
#[test]
fn a_plugins_child_wait_doesnt_hold_the_frame() {
    let root = folder("child-wait");
    let dir = waiter(
        &root,
        "child_waiter",
        "\"sleep\"",
        r#"use bevy::prelude::*;

#[derive(Resource, Default)]
struct Seen(u32);

fn count(mut seen: ResMut<Seen>) {
    seen.0 += 1;
    info!("count {}", seen.0);
}

fn child(seen: Res<Seen>) {
    if seen.0 == 3 {
        info!("waiting");
        match std::process::Command::new("sleep").arg("2").status() {
            Ok(status) => info!("child: {}", status.success()),
            Err(e) => info!("child: {:?}", e.kind()),
        }
    }
}

pub fn plugin(app: &mut App) {
    app.init_resource::<Seen>();
    app.add_systems(Update, (count, child.after(count)));
}
"#,
    );
    let mut app = started(with_waiter(&root, &dir));
    let started = std::time::Instant::now();
    let w = wait_between(
        &mut app,
        "count 3",
        "child:",
        std::time::Duration::from_secs(30),
    );
    let all = format!("{:?} {:?}", w.reports, w.logs);
    let texts: Vec<&str> = w.logs.iter().map(|(_, t)| t.as_str()).collect();
    assert!(texts.contains(&"child: true"), "{all}");
    assert!(
        started.elapsed() >= std::time::Duration::from_secs(2),
        "{all}"
    );
    // Frames went on through the wait, none held by it.
    assert!(w.frames.len() >= 5, "{:?} {all}", w.frames);
    let slowest = w.frames.iter().max().copied().unwrap_or_default();
    assert!(slowest < QUICK, "{slowest:?}: {all}");
    // `count` didn't run meanwhile: the plugin's instance was the call's.
    let at = |t: &str| texts.iter().position(|x| *x == t);
    assert_eq!(at("count 4"), None, "{all}");
    assert!(
        !w.reports.iter().any(|r| matches!(r, ModReport::Failed(_))),
        "{all}"
    );
}

/// While a plugin's call waits on the machine, its other systems don't
/// run, and its observers miss their events: counted in its
/// `ModHealth::missed_events`. Once the call ends, both run again.
#[cfg(unix)]
#[test]
fn a_pending_plugin_skips_its_other_systems_and_counts_events() {
    let root = folder("skips");
    let dir = waiter(
        &root,
        "skipper",
        "\"sleep\"",
        r#"use bevy::prelude::*;

#[derive(Resource, Default)]
struct Seen(u32);

fn count(mut seen: ResMut<Seen>) {
    seen.0 += 1;
    info!("count {}", seen.0);
}

fn wait(seen: Res<Seen>) {
    if seen.0 == 3 {
        info!("waiting");
        match std::process::Command::new("sleep").arg("2").status() {
            Ok(status) => info!("child: {}", status.success()),
            Err(e) => info!("child: {:?}", e.kind()),
        }
    }
}

fn tick() {
    info!("tick");
}

fn heard(_e: On<editor::ThemeChanged>) {
    info!("heard");
}

pub fn plugin(app: &mut App) {
    app.init_resource::<Seen>();
    app.add_systems(Update, (count, wait.after(count), tick));
    app.add_observer(heard);
}
"#,
    );
    let mut app = started(with_waiter(&root, &dir));
    let (mut reports, mut logs) = (Vec::new(), Vec::new());
    for _ in 0..200 {
        let (r, l) = frames(&mut app, 1);
        let began = l.iter().any(|(_, t)| t == "count 3");
        reports.extend(r);
        logs.extend(l);
        if began {
            break;
        }
    }
    assert!(
        logs.iter().any(|(_, t)| t == "count 3"),
        "{reports:?} {logs:?}"
    );
    let name = logs[0].0.clone();
    logs.clear();
    // The theme changes while the plugin waits: its observer misses it.
    let editor = &mut app
        .world_mut()
        .resource_mut::<oxeon_editor_app::Core>()
        .editor;
    let theme = editor
        .call_json(serde_json::json!({ "call": "theme.get" }))
        .unwrap();
    editor
        .call_json(
            serde_json::json!({ "call": "theme.define", "name": "mine.wait", "tokens": theme["tokens"] }),
        )
        .unwrap();
    editor.run_line(":theme mine.wait").unwrap();
    let w = wait_between(&mut app, "", "child:", std::time::Duration::from_secs(30));
    let all = format!("{:?} {:?}", w.reports, w.logs);
    let texts: Vec<&str> = w.logs.iter().map(|(_, t)| t.as_str()).collect();
    let ended = texts
        .iter()
        .position(|t| *t == "child: true")
        .unwrap_or_else(|| panic!("{all}"));
    // Nothing else of the plugin's ran while it waited.
    assert!(
        texts[..ended].iter().all(|t| *t != "tick" && *t != "heard"),
        "{all}"
    );
    let health = app
        .world()
        .resource::<oxeon::ModStatus>()
        .get(&name)
        .unwrap_or_else(|| panic!("no `{name}`"));
    assert_eq!(health.missed_events, 1, "{health:?}");
    // And after it, it runs again.
    let (_, after) = frames(&mut app, 2);
    assert!(after.iter().any(|(_, t)| t == "tick"), "{after:?}");
}

/// A plugin uninstalled while its call waits on the machine: the call is
/// dropped, and the child it waits for killed at once (not at the wait's
/// bound, 5 s).
#[cfg(target_os = "linux")]
#[test]
fn uninstalling_during_a_wait_ends_the_child() {
    let root = folder("uninstall-wait");
    let dir = waiter(
        &root,
        "leaving",
        "\"sh\"",
        r#"use bevy::prelude::*;

#[derive(Resource, Default)]
struct Seen(u32);

fn wait(mut seen: ResMut<Seen>) {
    seen.0 += 1;
    if seen.0 == 3 {
        info!("waiting");
        let script = "echo $$ > child; exec sleep 30";
        match std::process::Command::new("sh").arg("-c").arg(script).status() {
            Ok(status) => info!("child: {}", status.success()),
            Err(e) => info!("child: {:?}", e.kind()),
        }
    }
}

pub fn plugin(app: &mut App) {
    app.init_resource::<Seen>();
    app.add_systems(Update, wait);
}
"#,
    );
    let mut app = started(with_waiter(&root, &dir));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let pid: u32 = loop {
        frames(&mut app, 1);
        if let Ok(text) = std::fs::read_to_string(dir.join("child"))
            && let Ok(pid) = text.trim().parse()
        {
            break pid;
        }
        assert!(std::time::Instant::now() < deadline, "no child");
        std::thread::sleep(std::time::Duration::from_millis(10));
    };
    let runs = |pid: u32| {
        std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| {
            !stat
                .rsplit_once(") ")
                .is_some_and(|(_, s)| s.starts_with('Z'))
        })
    };
    assert!(runs(pid));
    app.world_mut()
        .resource_mut::<oxeon_editor_app::Core>()
        .editor
        .run_line(":uninstall leaving")
        .unwrap();
    let uninstalled = std::time::Instant::now();
    while runs(pid) {
        frames(&mut app, 1);
        assert!(
            uninstalled.elapsed() < std::time::Duration::from_secs(3),
            "{pid} still runs"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

/// A plugin uninstalled while a call waits on the machine: the call is
/// dropped, so the value it took and dropped (`Option::take()`) isn't
/// dropped again from the `Local` as the call found it (it's let go,
/// uncounted); the other system's `Local`, which the mod would drop in
/// the instance the call held, is let go with the mod, and said so.
#[cfg(target_os = "linux")]
#[test]
fn uninstalling_during_a_wait_drops_nothing_twice() {
    let root = folder("uninstall-wait-drop");
    let dir = waiter(
        &root,
        "dropping",
        "\"sh\"",
        r#"use bevy::prelude::*;

#[derive(Default)]
struct Loud { n: u32 }
impl Drop for Loud {
    fn drop(&mut self) { info!("dropped {}", self.n); }
}

fn wait(mut held: Local<Option<Loud>>, mut seen: Local<u32>) {
    *seen += 1;
    if *seen == 1 {
        *held = Some(Loud { n: 1 });
    }
    if *seen == 3 {
        drop(held.take());
        info!("waiting");
        let script = "echo $$ > child; exec sleep 30";
        let _ = std::process::Command::new("sh").arg("-c").arg(script).status();
    }
}

fn other(mut l: Local<Loud>) { l.n = 2; }

pub fn plugin(app: &mut App) {
    app.add_systems(Update, (wait, other));
}
"#,
    );
    let mut app = started(with_waiter(&root, &dir));
    let mut said = frames_until_waiting(&mut app, &dir);
    app.world_mut()
        .resource_mut::<oxeon_editor_app::Core>()
        .editor
        .run_line(":uninstall dropping")
        .unwrap();
    said.extend(frames_for_a_while(&mut app));
    // (What the call logged went with it.)
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(
        said[0].starts_with("1 value with `Drop` was let go without dropping as the mod went"),
        "{said:?}"
    );
}

/// A call that waited on the machine across frames doesn't write over
/// what changed meanwhile: its change to the resource is refused, and the
/// call changes nothing (it fails, saying so). Without a wait (or in
/// rustc's build, where nothing runs meanwhile) the counter would be 7.
#[cfg(unix)]
#[test]
fn a_write_back_over_changed_data_changes_nothing() {
    let root = folder("write-back");
    let dir = waiter(
        &root,
        "writer",
        "\"sleep\"",
        r#"use bevy::prelude::*;

#[derive(Resource, Default)]
struct Counter(u32);

#[derive(Resource, Default)]
struct Seen(u32);

fn count(mut seen: ResMut<Seen>) {
    seen.0 += 1;
    info!("count {}", seen.0);
}

fn bump(mut counter: ResMut<Counter>, seen: Res<Seen>) {
    if seen.0 == 3 {
        info!("waiting");
        let ok = std::process::Command::new("sleep").arg("1").status().is_ok();
        counter.0 = 7;
        info!("bumped: {}", ok);
    }
}

fn show(counter: Res<Counter>, seen: Res<Seen>) {
    if seen.0 == 5 {
        info!("counter: {}", counter.0);
    }
}

pub fn plugin(app: &mut App) {
    app.init_resource::<Counter>();
    app.init_resource::<Seen>();
    app.add_systems(Update, (count, bump.after(count), show.after(bump)));
}
"#,
    );
    let mut app = started(with_waiter(&root, &dir));
    let (mut reports, mut logs) = (Vec::new(), Vec::new());
    for _ in 0..200 {
        let (r, l) = frames(&mut app, 1);
        let began = l.iter().any(|(_, t)| t == "count 3");
        reports.extend(r);
        logs.extend(l);
        if began {
            break;
        }
    }
    assert!(
        logs.iter().any(|(_, t)| t == "count 3"),
        "{reports:?} {logs:?}"
    );
    // The game changes the counter while the call waits.
    let world = app.world_mut();
    let id = world
        .components()
        .iter_registered()
        .find(|(_, c)| format!("{:?}", c.name()).contains("Counter"))
        .map(|(id, _)| id)
        .expect("the plugin's `Counter`");
    let entity = world
        .query::<bevy_ecs::world::EntityRef>()
        .iter(world)
        .find(|e| e.contains_id(id))
        .map(|e| e.id())
        .expect("its resource");
    world
        .entity_mut(entity)
        .get_mut_by_id(id)
        .expect("there")
        .set_changed();
    let w = wait_between(&mut app, "", "counter:", std::time::Duration::from_secs(30));
    let all = format!("{:?} {:?}", w.reports, w.logs);
    let failed: Vec<_> = w
        .reports
        .iter()
        .filter_map(|r| match r {
            ModReport::Failed(f) => Some(f.error.as_str()),
            _ => None,
        })
        .collect();
    assert!(
        failed.iter().any(|m| m.contains(
            "`Counter` changed while the call waited on the machine: the call's change to it is refused, and the call changes nothing"
        )),
        "{all}"
    );
    // What it logged before is still shown; the counter stayed 0.
    assert!(w.logs.iter().any(|(_, t)| t == "bumped: true"), "{all}");
    assert!(w.logs.iter().any(|(_, t)| t == "counter: 0"), "{all}");
}

/// A plugin's wait past its bound (`MACHINE_WAIT`, 5 s) ends there: the
/// child is killed and `status` gives `TimedOut`, logged; the call goes
/// on (its 250 ms limit counts only its own code) and doesn't fail, and
/// no frame waited meanwhile. rustc's build of the same program waits the
/// 10 s and prints `child: true`; the editor's bound has no rustc
/// counterpart.
#[cfg(unix)]
#[test]
fn a_wait_past_its_bound_times_out_without_holding_the_frame() {
    let root = folder("call-limit");
    let dir = waiter(
        &root,
        "waiter",
        "\"sleep\"",
        r#"use bevy::prelude::*;

#[derive(Resource, Default)]
struct Seen(u32);

fn count(mut seen: ResMut<Seen>) {
    seen.0 += 1;
    info!("count {}", seen.0);
}

fn child(seen: Res<Seen>) {
    if seen.0 == 3 {
        info!("waiting");
        match std::process::Command::new("sleep").arg("10").status() {
            Ok(status) => info!("child: {}", status.success()),
            Err(e) => info!("child: {:?}", e.kind()),
        }
    }
}

pub fn plugin(app: &mut App) {
    app.init_resource::<Seen>();
    app.add_systems(Update, (count, child.after(count)));
}
"#,
    );
    let mut app = started(with_waiter(&root, &dir));
    let started = std::time::Instant::now();
    let w = wait_between(
        &mut app,
        "count 3",
        "child:",
        std::time::Duration::from_secs(60),
    );
    let all = format!("{:?} {:?}", w.reports, w.logs);
    assert!(w.logs.iter().any(|(_, t)| t == "child: TimedOut"), "{all}");
    // Killed at the bound, not at the child's end.
    let took = started.elapsed();
    assert!(took < std::time::Duration::from_secs(9), "{took:?}: {all}");
    let slowest = w.frames.iter().max().copied().unwrap_or_default();
    assert!(slowest < QUICK, "{slowest:?}: {all}");
    assert!(
        !w.reports.iter().any(|r| matches!(r, ModReport::Failed(_))),
        "{all}"
    );
}

/// A call looping waits, each within its bound, stays suspended no longer
/// than the plugin's limit across frames (`PluginBuild::call_wait`, 30 s
/// by default, 3 s here): it's then dropped (its child killed) and fails
/// with `TimedOut`, the system disabled by the editor's policy, and the
/// plugin's systems it kept from running run again from the next frame.
/// rustc's build loops forever; the editor's limit has no counterpart.
#[cfg(unix)]
#[test]
fn a_call_looping_waits_fails_at_the_pending_limit() {
    let root = folder("looping-waits");
    let dir = waiter(
        &root,
        "looping",
        "\"sleep\"",
        r#"use bevy::prelude::*;

#[derive(Resource, Default)]
struct Seen(u32);

fn count(mut seen: ResMut<Seen>) {
    seen.0 += 1;
    info!("count {}", seen.0);
}

fn waits(seen: Res<Seen>) {
    if seen.0 == 3 {
        info!("waiting");
        loop {
            let _ = std::process::Command::new("sleep").arg("1").status();
        }
    }
}

pub fn plugin(app: &mut App) {
    app.init_resource::<Seen>();
    app.add_systems(Update, (count, waits.after(count)));
}
"#,
    );
    let limit = std::time::Duration::from_secs(3);
    let mut app = oxeon_editor_app::app(with_waiter(&root, &dir));
    app.insert_resource(oxeon_editor_app::PluginBuild {
        call_wait: limit,
        ..Default::default()
    });
    app.finish();
    app.cleanup();
    let mut began = None;
    let (mut reports, mut logs, mut slowest) = (Vec::new(), Vec::new(), std::time::Duration::ZERO);
    let mut failed_at = None;
    let start = std::time::Instant::now();
    while start.elapsed() < std::time::Duration::from_secs(60) {
        let frame = std::time::Instant::now();
        let (r, l) = frames(&mut app, 1);
        let took = frame.elapsed();
        if l.iter().any(|(_, t)| t == "count 3") {
            began = Some(std::time::Instant::now());
        } else if began.is_some() {
            slowest = slowest.max(took);
        }
        let failed = r.iter().any(
            |r| matches!(r, ModReport::Failed(f) if f.kind == oxeon::ModFailureKind::TimedOut),
        );
        reports.extend(r);
        logs.extend(l);
        if failed {
            failed_at = Some(std::time::Instant::now());
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let all = format!("{reports:?} {logs:?}");
    let (Some(began), Some(failed_at)) = (began, failed_at) else {
        panic!("never began or failed: {all}")
    };
    let pending = failed_at - began;
    assert!(
        pending + std::time::Duration::from_millis(200) >= limit
            && pending < limit + std::time::Duration::from_secs(4),
        "{pending:?}: {all}"
    );
    assert!(slowest < QUICK, "{slowest:?}: {all}");
    // `count` didn't run meanwhile, and runs again from the next frame.
    let texts = |logs: &[(String, String)]| -> Vec<String> {
        logs.iter().map(|(_, t)| t.clone()).collect()
    };
    assert!(!texts(&logs).contains(&"count 4".to_owned()), "{all}");
    let (_, after) = frames(&mut app, 2);
    assert!(
        texts(&after).contains(&"count 4".to_owned()),
        "{after:?}: {all}"
    );
}

/// A call waiting in `FixedUpdate` when time is paused (so its schedule
/// no longer runs) still fails at the pending limit, dropped by
/// `resume_observers` in `First`: the plugin's other systems then run
/// again. Before, it stayed pending, and they never did.
#[cfg(unix)]
#[test]
fn a_call_waiting_in_a_schedule_that_stops_still_fails_at_the_limit() {
    let root = folder("paused-waits");
    let dir = waiter(
        &root,
        "paused",
        "\"sleep\"",
        r#"use bevy::prelude::*;

#[derive(Resource, Default)]
struct Seen(u32);

fn count(mut seen: ResMut<Seen>) {
    seen.0 += 1;
    info!("count {}", seen.0);
}

fn waits(seen: Res<Seen>) {
    if seen.0 >= 3 {
        loop {
            let _ = std::process::Command::new("sleep").arg("1").status();
        }
    }
}

pub fn plugin(app: &mut App) {
    app.init_resource::<Seen>();
    app.add_systems(Update, count);
    app.add_systems(FixedUpdate, waits);
}
"#,
    );
    let limit = std::time::Duration::from_secs(2);
    let mut app = oxeon_editor_app::app(with_waiter(&root, &dir));
    app.insert_resource(oxeon_editor_app::PluginBuild {
        call_wait: limit,
        ..Default::default()
    });
    app.finish();
    app.cleanup();
    let (mut reports, mut logs) = (Vec::new(), Vec::new());
    let counted =
        |logs: &[(String, String)]| logs.iter().filter(|(_, t)| t.starts_with("count ")).count();
    // Until `waits` suspends: `count` stops (three frames without one).
    let start = std::time::Instant::now();
    let mut quiet = 0;
    while quiet < 3 {
        assert!(
            start.elapsed() < std::time::Duration::from_secs(30),
            "{reports:?} {logs:?}"
        );
        let (r, l) = frames(&mut app, 1);
        let before = counted(&logs);
        reports.extend(r);
        logs.extend(l);
        quiet = if counted(&logs) >= 3 && counted(&logs) == before {
            quiet + 1
        } else {
            0
        };
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    // `FixedUpdate` stops running.
    app.world_mut()
        .resource_mut::<bevy_time::Time<bevy_time::Virtual>>()
        .pause();
    let paused_at = counted(&logs);
    let mut failed = false;
    while !failed {
        assert!(
            start.elapsed() < limit + std::time::Duration::from_secs(30),
            "never failed: {reports:?} {logs:?}"
        );
        let (r, l) = frames(&mut app, 1);
        failed = r.iter().any(|r| {
            matches!(r, ModReport::Failed(f)
            if f.kind == oxeon::ModFailureKind::TimedOut
                && f.error.contains("waited on the machine longer than"))
        });
        reports.extend(r);
        logs.extend(l);
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    // Its other system runs again.
    let (_, after) = frames(&mut app, 2);
    logs.extend(after);
    assert!(counted(&logs) > paused_at, "{reports:?} {logs:?}");
}

/// Changes the editor's theme (to a copy of the current one named
/// `name`), so plugins' observers of `editor::ThemeChanged` run in the
/// next frame.
fn retheme(app: &mut App, name: &str) {
    let editor = &mut app
        .world_mut()
        .resource_mut::<oxeon_editor_app::Core>()
        .editor;
    let theme = editor
        .call_json(serde_json::json!({ "call": "theme.get" }))
        .unwrap();
    editor
        .call_json(
            serde_json::json!({ "call": "theme.define", "name": name, "tokens": theme["tokens"] }),
        )
        .unwrap();
    editor.run_line(&format!(":theme {name}")).unwrap();
}

/// An observer's wait for a child suspends its call as a system's does:
/// Bevy's trigger returns at once, the editor's frames go on, and the
/// observer ends on a later frame with the child's status, as rustc's
/// build goes on with it (`child: true`). It's still an observer of the
/// editor's events after the wait: what it can't do from one (change the
/// theme, `in_event`) stays refused.
#[cfg(unix)]
#[test]
fn an_observers_child_wait_doesnt_hold_the_frame() {
    let root = folder("observer-wait");
    let dir = waiter(
        &root,
        "observing",
        "\"sleep\"",
        r#"use bevy::prelude::*;

fn heard(_e: On<editor::ThemeChanged>) {
    match std::process::Command::new("sleep").arg("2").status() {
        Ok(status) => info!("child: {}", status.success()),
        Err(e) => info!("child: {:?}", e.kind()),
    }
    match editor::theme::set("core.default") {
        Ok(_) => info!("set"),
        Err(e) => info!("{}", e.code),
    }
}

pub fn plugin(app: &mut App) {
    app.add_observer(heard);
}
"#,
    );
    let mut app = started(with_waiter(&root, &dir));
    frames(&mut app, 2);
    retheme(&mut app, "mine.slow");
    let started = std::time::Instant::now();
    let w = wait_between(&mut app, "", "in_event", std::time::Duration::from_secs(30));
    let all = format!("{:?} {:?}", w.reports, w.logs);
    let texts: Vec<&str> = w.logs.iter().map(|(_, t)| t.as_str()).collect();
    assert_eq!(texts, ["child: true", "in_event"], "{all}");
    assert!(
        started.elapsed() >= std::time::Duration::from_secs(2),
        "{all}"
    );
    assert!(w.frames.len() >= 5, "{:?} {all}", w.frames);
    let slowest = w.frames.iter().max().copied().unwrap_or_default();
    assert!(slowest < QUICK, "{slowest:?}: {all}");
    assert!(
        !w.reports.iter().any(|r| matches!(r, ModReport::Failed(_))),
        "{all}"
    );
}

/// A plugin whose observer waits a second, then writes its `Counter`; its
/// system shows the counter each frame.
const COUNTING_OBSERVER: &str = r#"use bevy::prelude::*;

#[derive(Resource, Default)]
struct Counter(u32);

fn heard(_e: On<editor::ThemeChanged>, mut counter: ResMut<Counter>) {
    let ok = std::process::Command::new("sleep").arg("1").status().is_ok();
    counter.0 = 7;
    info!("bumped: {}", ok);
}

fn show(counter: Res<Counter>) {
    info!("counter: {}", counter.0);
}

pub fn plugin(app: &mut App) {
    app.init_resource::<Counter>();
    app.add_systems(Update, show);
    app.add_observer(heard);
}
"#;

/// An observer's write-back lands when its call ends, on a later frame
/// than its event's: the plugin's systems see it from then on (and didn't
/// run meanwhile).
#[cfg(unix)]
#[test]
fn an_observers_write_back_lands_on_a_later_frame() {
    let root = folder("observer-write");
    let dir = waiter(&root, "observer_writer", "\"sleep\"", COUNTING_OBSERVER);
    let mut app = started(with_waiter(&root, &dir));
    frames(&mut app, 2);
    retheme(&mut app, "mine.write");
    let w = wait_between(
        &mut app,
        "",
        "counter: 7",
        std::time::Duration::from_secs(30),
    );
    let all = format!("{:?} {:?}", w.reports, w.logs);
    let texts: Vec<&str> = w.logs.iter().map(|(_, t)| t.as_str()).collect();
    let bumped = texts
        .iter()
        .position(|t| *t == "bumped: true")
        .unwrap_or_else(|| panic!("{all}"));
    // Nothing of the plugin's ran from its event (in `First`) until the
    // call ended.
    assert!(texts[..bumped].is_empty(), "{all}");
    assert_eq!(texts.last(), Some(&"counter: 7"), "{all}");
    assert!(w.frames.len() >= 5, "{:?} {all}", w.frames);
    let slowest = w.frames.iter().max().copied().unwrap_or_default();
    assert!(slowest < QUICK, "{slowest:?}: {all}");
}

/// An observer's write-back over data the game changed while its call
/// waited is refused as a system's is: the call fails and changes nothing.
#[cfg(unix)]
#[test]
fn an_observers_write_back_over_changed_data_changes_nothing() {
    let root = folder("observer-stale");
    let dir = waiter(&root, "observer_stale", "\"sleep\"", COUNTING_OBSERVER);
    let mut app = started(with_waiter(&root, &dir));
    frames(&mut app, 2);
    retheme(&mut app, "mine.stale");
    // The observer's frame: its call starts, and waits.
    let start = std::time::Instant::now();
    let (reports, logs) = frames(&mut app, 1);
    assert!(start.elapsed() < QUICK, "{reports:?} {logs:?}");
    // The game changes the counter while the call waits.
    let world = app.world_mut();
    let id = world
        .components()
        .iter_registered()
        .find(|(_, c)| format!("{:?}", c.name()).contains("Counter"))
        .map(|(id, _)| id)
        .expect("the plugin's `Counter`");
    let entity = world
        .query::<bevy_ecs::world::EntityRef>()
        .iter(world)
        .find(|e| e.contains_id(id))
        .map(|e| e.id())
        .expect("its resource");
    world
        .entity_mut(entity)
        .get_mut_by_id(id)
        .expect("there")
        .set_changed();
    let w = wait_between(&mut app, "", "counter:", std::time::Duration::from_secs(30));
    let all = format!("{:?} {:?}", w.reports, w.logs);
    assert!(
        w.reports.iter().any(|r| matches!(r, ModReport::Failed(f) if f.error.contains(
            "`Counter` changed while the call waited on the machine: the call's change to it is refused, and the call changes nothing"
        ))),
        "{all}"
    );
    assert!(w.logs.iter().any(|(_, t)| t == "bumped: true"), "{all}");
    assert!(w.logs.iter().any(|(_, t)| t == "counter: 0"), "{all}");
    assert!(!w.logs.iter().any(|(_, t)| t == "counter: 7"), "{all}");
}

/// A plugin uninstalled while its observer's call waits on the machine:
/// the call is dropped with the observer, and the child it waits for
/// killed at once (not at the wait's bound, 5 s).
#[cfg(target_os = "linux")]
#[test]
fn uninstalling_during_an_observers_wait_ends_the_child() {
    let root = folder("uninstall-observer");
    let dir = waiter(
        &root,
        "observer_leaving",
        "\"sh\"",
        r#"use bevy::prelude::*;

fn heard(_e: On<editor::ThemeChanged>) {
    let script = "echo $$ > child; exec sleep 30";
    match std::process::Command::new("sh").arg("-c").arg(script).status() {
        Ok(status) => info!("child: {}", status.success()),
        Err(e) => info!("child: {:?}", e.kind()),
    }
}

pub fn plugin(app: &mut App) {
    app.add_observer(heard);
}
"#,
    );
    let mut app = started(with_waiter(&root, &dir));
    frames(&mut app, 2);
    retheme(&mut app, "mine.leaving");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let pid: u32 = loop {
        frames(&mut app, 1);
        if let Ok(text) = std::fs::read_to_string(dir.join("child"))
            && let Ok(pid) = text.trim().parse()
        {
            break pid;
        }
        assert!(std::time::Instant::now() < deadline, "no child");
        std::thread::sleep(std::time::Duration::from_millis(10));
    };
    let runs = |pid: u32| {
        std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| {
            !stat
                .rsplit_once(") ")
                .is_some_and(|(_, s)| s.starts_with('Z'))
        })
    };
    assert!(runs(pid));
    app.world_mut()
        .resource_mut::<oxeon_editor_app::Core>()
        .editor
        .run_line(":uninstall observer_leaving")
        .unwrap();
    let uninstalled = std::time::Instant::now();
    while runs(pid) {
        frames(&mut app, 1);
        assert!(
            uninstalled.elapsed() < std::time::Duration::from_secs(3),
            "{pid} still runs"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

/// Runs frames until the plugin's child wrote `dir/child` (at most 30
/// s, none failing): its call waits on it. What the plugin logged.
#[cfg(unix)]
fn frames_until_waiting(app: &mut App, dir: &Path) -> Vec<String> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let mut said = Vec::new();
    while !dir.join("child").exists() {
        let (reports, logs) = frames(app, 1);
        assert!(
            !reports.iter().any(|r| matches!(r, ModReport::Failed(_))),
            "{reports:?} {said:?}"
        );
        said.extend(logs.into_iter().map(|(_, t)| t));
        assert!(std::time::Instant::now() < deadline, "no wait: {said:?}");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    said
}

/// Runs frames for half a second, each quick: what was logged, and
/// what failed.
#[cfg(unix)]
fn frames_for_a_while(app: &mut App) -> Vec<String> {
    let started = std::time::Instant::now();
    let mut said = Vec::new();
    while started.elapsed() < std::time::Duration::from_millis(500) {
        let start = std::time::Instant::now();
        let (reports, logs) = frames(app, 1);
        assert!(
            start.elapsed() < QUICK,
            "a frame took {:?}",
            start.elapsed()
        );
        said.extend(logs.into_iter().map(|(_, t)| t));
        said.extend(reports.into_iter().filter_map(|r| match r {
            ModReport::Failed(f) => Some(format!("failed: {}", f.error)),
            _ => None,
        }));
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    said
}

/// A plugin whose entity's closure observer captures an `Option<Loud>`,
/// takes and drops it, then waits on a child that never ends (and writes
/// its pid to `child`). Its call dropped during the wait, what it logged
/// goes with it.
const CAPTURING_OBSERVER: &str = r#"use bevy::prelude::*;

#[derive(Component)]
struct Watched;

#[derive(Component)]
struct Ping;

struct Loud { n: u32 }
impl Drop for Loud {
    fn drop(&mut self) { info!("dropped {}", self.n); }
}

#[derive(Resource, Default)]
struct Seen(u32);

fn setup(mut commands: Commands) {
    let mut held = Some(Loud { n: 1 });
    let panel = editor::ui::panel("main", "Watching", "left").unwrap();
    commands.spawn((Watched, ChildOf(panel.entity))).observe(move |_p: On<Insert<Ping>>| {
        drop(held.take());
        let script = "echo $$ > child; exec sleep 30";
        match std::process::Command::new("sh").arg("-c").arg(script).status() {
            Ok(status) => info!("waited: {}", status.success()),
            Err(e) => info!("waited: {:?}", e.kind()),
        }
    });
}

fn ping(mut seen: ResMut<Seen>, q: Query<Entity, With<Watched>>, mut commands: Commands) {
    seen.0 += 1;
    if seen.0 == 3 {
        for e in &q {
            commands.entity(e).insert(Ping);
        }
    }
}

pub fn plugin(app: &mut App) {
    app.init_resource::<Seen>();
    app.add_systems(Startup, setup);
    app.add_systems(Update, ping);
}
"#;

/// The plugin's `Watched` entity.
#[cfg(unix)]
fn watched(app: &mut App) -> bevy_ecs::entity::Entity {
    let world = app.world_mut();
    let id = world
        .components()
        .iter_registered()
        .find(|(_, c)| format!("{:?}", c.name()) == "\"capturing::Watched\"")
        .map(|(id, _)| id)
        .expect("the plugin's `Watched`");
    world
        .query::<bevy_ecs::world::EntityRef>()
        .iter(world)
        .find(|e| e.contains_id(id))
        .map(|e| e.id())
        .expect("its entity")
}

/// A closure observer's call dropped while it waits (`end`): what the
/// call took out of its captures and dropped isn't dropped again from the
/// captures as the call found them (it was the call's, and dropped by
/// it). What the plugin logged.
#[cfg(unix)]
fn observer_captures_dropped(name: &str, end: impl FnOnce(&mut App)) -> Vec<String> {
    let root = folder(name);
    let dir = waiter(&root, "capturing", "\"sh\"", CAPTURING_OBSERVER);
    let mut app = started(with_waiter(&root, &dir));
    let mut said = frames_until_waiting(&mut app, &dir);
    end(&mut app);
    said.extend(frames_for_a_while(&mut app));
    said
}

/// Its entity despawned while a closure observer's call waits: Bevy drops
/// the observer, and the call with it, and the value the call took from
/// its captures and dropped is dropped once.
#[cfg(target_os = "linux")]
#[test]
fn despawning_during_an_observers_wait_drops_its_captures_once() {
    let said = observer_captures_dropped("observer-despawn-drop", |app| {
        let e = watched(app);
        app.world_mut().despawn(e);
    });
    assert!(said.is_empty(), "{said:?}");
}

/// The same with the plugin uninstalled during the wait.
#[cfg(target_os = "linux")]
#[test]
fn uninstalling_during_an_observers_wait_drops_its_captures_once() {
    let said = observer_captures_dropped("observer-uninstall-drop", |app| {
        app.world_mut()
            .resource_mut::<oxeon_editor_app::Core>()
            .editor
            .run_line(":uninstall capturing")
            .unwrap();
    });
    assert!(said.is_empty(), "{said:?}");
}

/// A closure observer's call dropped past its bound leaves its captures
/// as it found them, so they're let go without `Drop` when the plugin
/// goes: the value the call took and dropped isn't dropped again. (A later
/// call that ends would make them its own again, but the editor disables
/// a system or observer that fails, so none runs.)
#[cfg(unix)]
#[test]
fn an_observers_timed_out_call_leaves_its_captures_let_go() {
    let root = folder("observer-timeout-drop");
    let dir = waiter(
        &root,
        "timing_out",
        "\"sleep\"",
        r#"use bevy::prelude::*;

#[derive(Component)]
struct Watched;

#[derive(Component)]
struct Ping;

struct Loud { n: u32 }
impl Drop for Loud {
    fn drop(&mut self) { info!("dropped {}", self.n); }
}

#[derive(Resource, Default)]
struct Seen(u32);

fn setup(mut commands: Commands) {
    let mut held = Some(Loud { n: 1 });
    let panel = editor::ui::panel("main", "Watching", "left").unwrap();
    commands.spawn((Watched, ChildOf(panel.entity))).observe(move |_p: On<Insert<Ping>>| {
        drop(held.take());
        loop {
            let _ = std::process::Command::new("sleep").arg("1").status();
        }
    });
}

fn ping(mut seen: ResMut<Seen>, q: Query<Entity, With<Watched>>, mut commands: Commands) {
    seen.0 += 1;
    if seen.0 == 3 {
        for e in &q {
            commands.entity(e).insert(Ping);
        }
    }
}

pub fn plugin(app: &mut App) {
    app.init_resource::<Seen>();
    app.add_systems(Startup, setup);
    app.add_systems(Update, ping);
}
"#,
    );
    let mut app = oxeon_editor_app::app(with_waiter(&root, &dir));
    app.insert_resource(oxeon_editor_app::PluginBuild {
        call_wait: std::time::Duration::from_secs(1),
        ..Default::default()
    });
    app.finish();
    app.cleanup();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let (mut said, mut failed) = (Vec::new(), Vec::new());
    while failed.is_empty() {
        let (reports, logs) = frames(&mut app, 1);
        failed.extend(reports.into_iter().filter_map(|r| match r {
            ModReport::Failed(f) => Some(f.error),
            _ => None,
        }));
        said.extend(logs.into_iter().map(|(_, t)| t));
        assert!(std::time::Instant::now() < deadline, "{said:?} {failed:?}");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(failed.len(), 1, "{failed:?}");
    assert!(
        failed[0].contains("waited on the machine longer than"),
        "{failed:?}"
    );
    app.world_mut()
        .resource_mut::<oxeon_editor_app::Core>()
        .editor
        .run_line(":uninstall timing_out")
        .unwrap();
    said.extend(frames_for_a_while(&mut app));
    // (What the call logged, its "dropped 1", went with it.)
    assert!(said.is_empty(), "{said:?}");
}

/// An observer triggering what it observes, waiting on a child each time,
/// is refused at the depth one that doesn't wait is: the depth its call
/// started at is kept across its waits.
#[cfg(unix)]
#[test]
fn an_observer_waiting_between_its_triggers_stops_at_the_depth_limit() {
    let root = folder("observer-depth");
    let dir = waiter(
        &root,
        "deep",
        "\"sleep\"",
        r#"use bevy::prelude::*;

#[derive(Event)]
struct Again {
    n: u32,
}

fn start(mut done: Local<bool>, mut commands: Commands) {
    if !*done {
        *done = true;
        commands.trigger(Again { n: 1 });
    }
}

fn again(e: On<Again>, mut commands: Commands) {
    let _ = std::process::Command::new("sleep").arg("0").status();
    info!("level {}", e.n);
    commands.trigger(Again { n: e.n + 1 });
}

pub fn plugin(app: &mut App) {
    app.add_systems(Update, start);
    app.add_observer(again);
}
"#,
    );
    let mut app = started(with_waiter(&root, &dir));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let mut said = Vec::new();
    let failed = loop {
        let (reports, logs) = frames(&mut app, 1);
        said.extend(logs.into_iter().map(|(_, t)| t));
        if let Some(f) = reports.into_iter().find_map(|r| match r {
            ModReport::Failed(f) => Some(f),
            _ => None,
        }) {
            break f;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "never refused: {} levels",
            said.len()
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    };
    assert!(failed.error.contains("nested 64 deep"), "{failed:?}");
    assert_eq!(
        said.last().map(String::as_str),
        Some("level 64"),
        "{said:?}"
    );
}

/// A wait inside `catch_unwind` (its closure runs on a nested fiber)
/// suspends the call as any other wait does: the frames go on, the
/// closure goes on with the child's status, and a panic after the wait is
/// caught, as in rustc's build (`child: true`, `caught`).
#[cfg(unix)]
#[test]
fn a_wait_inside_catch_unwind_doesnt_hold_the_frame() {
    let root = folder("catch-wait");
    let dir = waiter(
        &root,
        "catcher",
        "\"sleep\"",
        r#"use bevy::prelude::*;

#[derive(Resource, Default)]
struct Seen(u32);

fn count(mut seen: ResMut<Seen>) {
    seen.0 += 1;
    info!("count {}", seen.0);
}

fn child(seen: Res<Seen>) {
    if seen.0 == 3 {
        let waited = std::panic::catch_unwind(|| {
            std::process::Command::new("sleep").arg("1").status().map(|s| s.success())
        });
        match waited {
            Ok(Ok(ok)) => info!("child: {}", ok),
            Ok(Err(e)) => info!("child: {:?}", e.kind()),
            Err(_) => info!("panicked"),
        }
        let caught = std::panic::catch_unwind(|| {
            let ok = std::process::Command::new("sleep").arg("1").status().is_ok();
            if ok {
                panic!("after the wait");
            }
        });
        info!("{}", if caught.is_err() { "caught" } else { "not caught" });
    }
}

pub fn plugin(app: &mut App) {
    app.init_resource::<Seen>();
    app.add_systems(Update, (count, child.after(count)));
}
"#,
    );
    let mut app = started(with_waiter(&root, &dir));
    let started = std::time::Instant::now();
    let w = wait_between(
        &mut app,
        "count 3",
        "caught",
        std::time::Duration::from_secs(30),
    );
    let all = format!("{:?} {:?}", w.reports, w.logs);
    let texts: Vec<&str> = w.logs.iter().map(|(_, t)| t.as_str()).collect();
    assert!(texts.contains(&"child: true"), "{all}");
    assert!(texts.contains(&"caught"), "{all}");
    assert!(
        started.elapsed() >= std::time::Duration::from_secs(2),
        "{all}"
    );
    assert!(w.frames.len() >= 5, "{:?} {all}", w.frames);
    let slowest = w.frames.iter().max().copied().unwrap_or_default();
    assert!(slowest < QUICK, "{slowest:?}: {all}");
    assert!(
        !w.reports.iter().any(|r| matches!(r, ModReport::Failed(_))),
        "{all}"
    );
}

/// A plugin uninstalled while a wait inside `catch_unwind` (on a nested
/// fiber) is pending: the call is dropped whole, what it took from its
/// `Local` and dropped isn't dropped again, and the frames go on.
#[cfg(target_os = "linux")]
#[test]
fn uninstalling_during_a_wait_inside_catch_unwind_drops_nothing_twice() {
    let root = folder("uninstall-catch-wait");
    let dir = waiter(
        &root,
        "catching",
        "\"sh\"",
        r#"use bevy::prelude::*;

#[derive(Default)]
struct Loud { n: u32 }
impl Drop for Loud {
    fn drop(&mut self) { info!("dropped {}", self.n); }
}

fn wait(mut held: Local<Option<Loud>>, mut seen: Local<u32>) {
    *seen += 1;
    if *seen == 1 {
        *held = Some(Loud { n: 1 });
    }
    if *seen == 3 {
        drop(held.take());
        info!("waiting");
        let waited = std::panic::catch_unwind(|| {
            let script = "echo $$ > child; exec sleep 30";
            std::process::Command::new("sh").arg("-c").arg(script).status().is_ok()
        });
        info!("waited {}", waited.is_ok());
    }
}

fn other(mut l: Local<Loud>) { l.n = 2; }

pub fn plugin(app: &mut App) {
    app.add_systems(Update, (wait, other));
}
"#,
    );
    let mut app = started(with_waiter(&root, &dir));
    let mut said = frames_until_waiting(&mut app, &dir);
    app.world_mut()
        .resource_mut::<oxeon_editor_app::Core>()
        .editor
        .run_line(":uninstall catching")
        .unwrap();
    said.extend(frames_for_a_while(&mut app));
    // What the call logged went with it; the other system's `Local`,
    // which the mod would drop in the instance the call held, is let go
    // with the mod, and said so.
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(
        said[0].starts_with("1 value with `Drop` was let go without dropping as the mod went"),
        "{said:?}"
    );
}

/// A wait in a panic hook (`std::panic::set_hook`; the host calls the hook
/// back from the panic) suspends the call as any other wait does: the
/// frames go on, the hook goes on with the child's status, and the panic
/// is then caught, as in rustc's build (`hook: true`, `caught`).
#[cfg(unix)]
#[test]
fn a_wait_in_a_panic_hook_doesnt_hold_the_frame() {
    let root = folder("hook-wait");
    let dir = waiter(
        &root,
        "hooked",
        "\"sleep\"",
        r#"use bevy::prelude::*;

#[derive(Resource, Default)]
struct Seen(u32);

fn count(mut seen: ResMut<Seen>) {
    seen.0 += 1;
    info!("count {}", seen.0);
}

fn child(seen: Res<Seen>) {
    if seen.0 == 3 {
        std::panic::set_hook(Box::new(|_| {
            let ok = std::process::Command::new("sleep").arg("1").status().is_ok_and(|s| s.success());
            info!("hook: {}", ok);
        }));
        let caught = std::panic::catch_unwind(|| {
            panic!("to the hook");
        });
        info!("{}", if caught.is_err() { "caught" } else { "not caught" });
    }
}

pub fn plugin(app: &mut App) {
    app.init_resource::<Seen>();
    app.add_systems(Update, (count, child.after(count)));
}
"#,
    );
    let mut app = started(with_waiter(&root, &dir));
    let started = std::time::Instant::now();
    let w = wait_between(
        &mut app,
        "count 3",
        "caught",
        std::time::Duration::from_secs(30),
    );
    let all = format!("{:?} {:?}", w.reports, w.logs);
    let texts: Vec<&str> = w.logs.iter().map(|(_, t)| t.as_str()).collect();
    assert!(texts.contains(&"hook: true"), "{all}");
    assert!(texts.contains(&"caught"), "{all}");
    assert!(
        started.elapsed() >= std::time::Duration::from_secs(1),
        "{all}"
    );
    assert!(w.frames.len() >= 3, "{:?} {all}", w.frames);
    let slowest = w.frames.iter().max().copied().unwrap_or_default();
    assert!(slowest < QUICK, "{slowest:?}: {all}");
    assert!(
        !w.reports.iter().any(|r| matches!(r, ModReport::Failed(_))),
        "{all}"
    );
}

/// Runs frames until the plugin's call fails (at most 30 s): each frame's
/// time, the reports and what was logged.
fn frames_until_failed(app: &mut App) -> Waited {
    let (mut reports, mut logs, mut frames) = (Vec::new(), Vec::new(), Vec::new());
    let started = std::time::Instant::now();
    while started.elapsed() < std::time::Duration::from_secs(30) {
        let start = std::time::Instant::now();
        let (r, l) = self::frames(app, 1);
        frames.push(start.elapsed());
        let failed = r.iter().any(|r| matches!(r, ModReport::Failed(_)));
        reports.extend(r);
        logs.extend(l);
        if failed {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    Waited {
        frames,
        reports,
        logs,
    }
}

/// What a plugin's call that failed after its panic hook waited a second
/// shows: it failed as a panic with its text (not as `TimedOut`), after
/// the wait, and no frame was held meanwhile.
fn assert_failed_after_the_hook(w: &Waited, started: std::time::Instant) {
    let all = format!("{:?} {:?}", w.reports, w.logs);
    let failure = w
        .reports
        .iter()
        .find_map(|r| match r {
            ModReport::Failed(f) => Some(f),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no failure: {all}"));
    assert_eq!(failure.kind, oxeon::ModFailureKind::Panic, "{all}");
    assert!(failure.error.contains("to the hook"), "{all}");
    assert!(
        started.elapsed() >= std::time::Duration::from_secs(1),
        "{all}"
    );
    let slowest = w.frames.iter().max().copied().unwrap_or_default();
    assert!(slowest < QUICK, "{slowest:?}: {all}");
}

/// A panic not caught after its hook waited on a child: the hook's wait
/// suspends the call off the frame, and the call then fails as the panic
/// it is, with its text, not as a wait past the call's time limit.
#[cfg(unix)]
#[test]
fn a_panic_after_its_hooks_wait_fails_the_call_as_a_panic() {
    let root = folder("hook-wait-uncaught");
    let dir = waiter(
        &root,
        "unhooked",
        "\"sleep\"",
        r#"use bevy::prelude::*;

fn child(mut seen: Local<u32>) {
    *seen += 1;
    if *seen == 3 {
        std::panic::set_hook(Box::new(|_| {
            let ok = std::process::Command::new("sleep").arg("1").status().is_ok();
            info!("hook: {}", ok);
        }));
        panic!("to the hook");
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Update, child);
}
"#,
    );
    let mut app = started(with_waiter(&root, &dir));
    let started = std::time::Instant::now();
    let w = frames_until_failed(&mut app);
    assert_failed_after_the_hook(&w, started);
}

/// An observer's panic hook waiting on a child: the observer's call is
/// suspended as a system's is, and fails as a panic once the hook returns.
#[cfg(unix)]
#[test]
fn an_observers_panic_hook_wait_doesnt_hold_the_frame() {
    let root = folder("observer-hook-wait");
    let dir = waiter(
        &root,
        "observing-hook",
        "\"sleep\"",
        r#"use bevy::prelude::*;

fn heard(_e: On<editor::ThemeChanged>) {
    std::panic::set_hook(Box::new(|_| {
        let ok = std::process::Command::new("sleep").arg("1").status().is_ok();
        info!("hook: {}", ok);
    }));
    panic!("to the hook");
}

pub fn plugin(app: &mut App) {
    app.add_observer(heard);
}
"#,
    );
    let mut app = started(with_waiter(&root, &dir));
    frames(&mut app, 2);
    retheme(&mut app, "mine.slow");
    let started = std::time::Instant::now();
    let w = frames_until_failed(&mut app);
    assert_failed_after_the_hook(&w, started);
}
/// A plugin uninstalled while its panic hook waits on the machine: the
/// call is dropped whole, the child killed at once (not at the wait's
/// bound, 5 s), and the frames go on.
#[cfg(target_os = "linux")]
#[test]
fn uninstalling_during_a_wait_in_a_panic_hook_ends_the_child() {
    let root = folder("uninstall-hook-wait");
    let dir = waiter(
        &root,
        "hooking",
        "\"sh\"",
        r#"use bevy::prelude::*;

fn wait(mut seen: Local<u32>) {
    *seen += 1;
    if *seen == 3 {
        std::panic::set_hook(Box::new(|_| {
            let script = "echo $$ > child; exec sleep 30";
            let ok = std::process::Command::new("sh").arg("-c").arg(script).status().is_ok();
            info!("hook waited {}", ok);
        }));
        panic!("to the hook");
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Update, wait);
}
"#,
    );
    let mut app = started(with_waiter(&root, &dir));
    let said = frames_until_waiting(&mut app, &dir);
    let pid: u32 = std::fs::read_to_string(dir.join("child"))
        .ok()
        .and_then(|t| t.trim().parse().ok())
        .unwrap_or_else(|| panic!("no pid: {said:?}"));
    let runs = |pid: u32| {
        std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| {
            !stat
                .rsplit_once(") ")
                .is_some_and(|(_, s)| s.starts_with('Z'))
        })
    };
    app.world_mut()
        .resource_mut::<oxeon_editor_app::Core>()
        .editor
        .run_line(":uninstall hooking")
        .unwrap();
    let uninstalled = std::time::Instant::now();
    while runs(pid) {
        frames_for_a_while(&mut app);
        assert!(
            uninstalled.elapsed() < std::time::Duration::from_secs(3),
            "{pid} still runs"
        );
    }
    let said = frames_for_a_while(&mut app);
    assert!(
        !said.iter().any(|t| t.starts_with("hook waited")),
        "{said:?}"
    );
}
/// Installs the plugin `name` granted `net` to connect to `127.0.0.1:port`,
/// with `source` (`PORT` in it replaced by `port`) as its `src/lib.ox`:
/// the editor with it installed.
fn with_netter(root: &Path, name: &str, port: u16, source: &str) -> Editor {
    let dir = root.join(name);
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(
        dir.join("Oxeon.toml"),
        format!(
            "[package]\nname = \"{name}\"\nkind = \"mod\"\n\n[editor]\napi = 0\n\n[sandbox]\nnet = {{ connect = [\"127.0.0.1:{port}\"] }}\n"
        ),
    )
    .unwrap();
    std::fs::write(
        dir.join("src/lib.ox"),
        source.replace("PORT", &port.to_string()),
    )
    .unwrap();
    let mut editor = Editor::with_config(root.join("config"));
    editor
        .run_line(&format!(":install \"{}\" net", dir.display()))
        .unwrap();
    editor
}

/// A plugin reading at its third frame from a connection to `PORT`:
/// `read: <what came>` once the read ends.
const READER: &str = r#"use bevy::prelude::*;
use std::io::Read;

#[derive(Resource, Default)]
struct Seen(u32);

fn count(mut seen: ResMut<Seen>) {
    seen.0 += 1;
    info!("count {}", seen.0);
}

fn read(seen: Res<Seen>) {
    if seen.0 == 3 {
        match std::net::TcpStream::connect("127.0.0.1:PORT") {
            Ok(mut stream) => {
                info!("reading");
                let mut bytes = [0u8; 8];
                match stream.read(&mut bytes) {
                    Ok(n) => info!("read: {}", String::from_utf8_lossy(&bytes[..n])),
                    Err(e) => info!("read: {:?}", e.kind()),
                }
            }
            Err(e) => info!("read: {:?}", e.kind()),
        }
    }
}

pub fn plugin(app: &mut App) {
    app.init_resource::<Seen>();
    app.add_systems(Update, (count, read.after(count)));
}
"#;

/// A listener whose connections are sent on the channel it returns, as
/// they're accepted.
fn listener() -> (u16, std::sync::mpsc::Receiver<std::net::TcpStream>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (send, accepted) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            if send.send(stream).is_err() {
                break;
            }
        }
    });
    (port, accepted)
}

/// A plugin's read from a connection that sends nothing for 2 s waits on
/// its machine thread: its call is suspended, the editor's frames go on,
/// and the call goes on with what came, as rustc's build reads it
/// (`read: hi`).
#[test]
fn a_plugins_socket_read_doesnt_hold_the_frame() {
    let root = folder("net-read");
    let (port, accepted) = listener();
    // Sends `hi` 2 s after the connection, and keeps it open.
    std::thread::spawn(move || {
        if let Ok(mut stream) = accepted.recv() {
            std::thread::sleep(std::time::Duration::from_secs(2));
            let _ = std::io::Write::write_all(&mut stream, b"hi");
            std::thread::sleep(std::time::Duration::from_secs(30));
        }
    });
    let mut app = started(with_netter(&root, "net_reader", port, READER));
    let started = std::time::Instant::now();
    let w = wait_between(
        &mut app,
        "count 3",
        "read:",
        std::time::Duration::from_secs(30),
    );
    let all = format!("{:?} {:?}", w.reports, w.logs);
    let texts: Vec<&str> = w.logs.iter().map(|(_, t)| t.as_str()).collect();
    assert!(texts.contains(&"read: hi"), "{all}");
    assert!(
        started.elapsed() >= std::time::Duration::from_secs(2),
        "{all}"
    );
    assert!(w.frames.len() >= 5, "{:?} {all}", w.frames);
    let slowest = w.frames.iter().max().copied().unwrap_or_default();
    assert!(slowest < QUICK, "{slowest:?}: {all}");
    assert!(
        !w.reports.iter().any(|r| matches!(r, ModReport::Failed(_))),
        "{all}"
    );
}

/// A plugin's connect to a listener whose backlog is full (its SYN
/// dropped until the listener accepts, as a far, slow server's would be)
/// waits on its machine thread too: the frames go on, and the call goes
/// on connected once the listener accepts (`connect: ok`, as in rustc's
/// build).
#[cfg(target_os = "linux")]
#[test]
fn a_plugins_connect_doesnt_hold_the_frame() {
    let root = folder("net-connect");
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    // A backlog of none: one connection waiting fills it (Linux).
    socket2::SockRef::from(&listener).listen(0).unwrap();
    let at = listener.local_addr().unwrap();
    let mut filling = Vec::new();
    loop {
        match std::net::TcpStream::connect_timeout(&at, std::time::Duration::from_millis(200)) {
            Ok(s) => filling.push(s),
            Err(_) => break,
        }
        assert!(filling.len() < 64, "the backlog never filled");
    }
    let mut app = started(with_netter(
        &root,
        "net_connecting",
        port,
        r#"use bevy::prelude::*;

#[derive(Resource, Default)]
struct Seen(u32);

fn count(mut seen: ResMut<Seen>) {
    seen.0 += 1;
    info!("count {}", seen.0);
}

fn connect(seen: Res<Seen>) {
    if seen.0 == 3 {
        match std::net::TcpStream::connect("127.0.0.1:PORT") {
            Ok(_) => info!("connect: ok"),
            Err(e) => info!("connect: {:?}", e.kind()),
        }
    }
}

pub fn plugin(app: &mut App) {
    app.init_resource::<Seen>();
    app.add_systems(Update, (count, connect.after(count)));
}
"#,
    ));
    let mut logs = Vec::new();
    while !logs.iter().any(|(_, t): &(String, String)| t == "count 3") {
        logs.extend(frames(&mut app, 1).1);
        assert!(logs.len() < 400, "{logs:?}");
    }
    let started = std::time::Instant::now();
    // The listener accepts after half a second: the plugin's SYN, sent
    // again a second after the first, gets through then.
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(500));
        let mut kept = Vec::new();
        while let Ok(s) = listener.accept() {
            kept.push(s);
            if kept.len() > filling.len() {
                std::thread::sleep(std::time::Duration::from_secs(30));
            }
        }
    });
    let w = wait_between(&mut app, "", "connect:", std::time::Duration::from_secs(30));
    let all = format!("{:?} {:?}", w.reports, w.logs);
    let texts: Vec<&str> = w.logs.iter().map(|(_, t)| t.as_str()).collect();
    assert!(texts.contains(&"connect: ok"), "{all}");
    assert!(
        started.elapsed() >= std::time::Duration::from_millis(500),
        "{all}"
    );
    assert!(w.frames.len() >= 5, "{:?} {all}", w.frames);
    let slowest = w.frames.iter().max().copied().unwrap_or_default();
    assert!(slowest < QUICK, "{slowest:?}: {all}");
}

/// A plugin uninstalled while its read waits: the call is dropped and the
/// wait ends at once (not at its bound, 5 s), so the plugin's machine
/// thread lets the connection go and the other end sees it closed.
#[cfg(unix)]
#[test]
fn uninstalling_during_a_read_frees_the_plugin() {
    let root = folder("net-uninstall");
    let (port, accepted) = listener();
    let mut app = started(with_netter(&root, "net_leaving", port, READER));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let mut logs = Vec::new();
    // (A call's logs come when it ends: `count 3` is the frame it starts.)
    while !logs.iter().any(|(_, t): &(String, String)| t == "count 3") {
        logs.extend(frames(&mut app, 1).1);
        assert!(std::time::Instant::now() < deadline, "{logs:?}");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let mut peer = accepted
        .recv_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    peer.set_nonblocking(true).unwrap();
    // Still waiting a few frames on.
    let (reports, more) = frames(&mut app, 3);
    logs.extend(more);
    assert!(
        !logs.iter().any(|(_, t)| t.starts_with("read:")),
        "{logs:?}"
    );
    assert!(
        !reports.iter().any(|r| matches!(r, ModReport::Failed(_))),
        "{reports:?}"
    );
    app.world_mut()
        .resource_mut::<oxeon_editor_app::Core>()
        .editor
        .run_line(":uninstall net_leaving")
        .unwrap();
    let uninstalled = std::time::Instant::now();
    loop {
        let start = std::time::Instant::now();
        frames(&mut app, 1);
        assert!(
            start.elapsed() < QUICK,
            "a slow frame: {:?}",
            start.elapsed()
        );
        match std::io::Read::read(&mut peer, &mut [0u8; 8]) {
            Ok(0) => break,
            Ok(n) => panic!("{n} bytes"),
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
            Err(_) => break,
        }
        assert!(
            uninstalled.elapsed() < std::time::Duration::from_secs(3),
            "the connection is still open"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

/// An observer's read from a connection that sends nothing for a second
/// suspends its call as a system's does: the frames go on, and the
/// observer ends on a later frame with what came, as rustc's build reads
/// it (`read: 0`, the peer closing).
#[test]
fn an_observers_read_doesnt_hold_the_frame() {
    let root = folder("net-observer");
    let (port, accepted) = listener();
    std::thread::spawn(move || {
        for stream in accepted.iter() {
            std::thread::sleep(std::time::Duration::from_secs(1));
            drop(stream);
        }
    });
    let mut app = started(with_netter(
        &root,
        "net_observing",
        port,
        r#"use bevy::prelude::*;
use std::io::Read;

fn heard(_e: On<editor::ThemeChanged>) {
    match std::net::TcpStream::connect("127.0.0.1:PORT") {
        Ok(mut stream) => {
            let mut bytes = [0u8; 8];
            match stream.read(&mut bytes) {
                Ok(n) => info!("read: {}", n),
                Err(e) => info!("read: {:?}", e.kind()),
            }
        }
        Err(e) => info!("connect: {:?}", e.kind()),
    }
}

pub fn plugin(app: &mut App) {
    app.add_observer(heard);
}
"#,
    ));
    frames(&mut app, 2);
    retheme(&mut app, "mine.net");
    let w = wait_between(&mut app, "", "read:", std::time::Duration::from_secs(30));
    let all = format!("{:?} {:?}", w.reports, w.logs);
    assert!(w.logs.iter().any(|(_, t)| t == "read: 0"), "{all}");
    assert!(w.frames.len() >= 5, "{:?} {all}", w.frames);
    let slowest = w.frames.iter().max().copied().unwrap_or_default();
    assert!(slowest < QUICK, "{slowest:?}: {all}");
    assert!(
        !w.reports.iter().any(|r| matches!(r, ModReport::Failed(_))),
        "{all}"
    );
}

/// A plugin polling a UDP socket it made non-blocking, with nothing to
/// read, gets `WouldBlock` at once, as rustc's build does: the call isn't
/// suspended, so the system runs every frame (`poll N` each frame).
#[cfg(unix)]
#[test]
fn a_non_blocking_poll_answers_in_its_frame() {
    let root = folder("net-nonblocking");
    let port = std::net::UdpSocket::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let dir = root.join("net_polling");
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(
        dir.join("Oxeon.toml"),
        format!(
            "[package]\nname = \"net_polling\"\nkind = \"mod\"\n\n[editor]\napi = 0\n\n[sandbox]\nnet = {{ listen = [\"127.0.0.1:{port}\"] }}\n"
        ),
    )
    .unwrap();
    std::fs::write(
        dir.join("src/lib.ox"),
        r#"use bevy::prelude::*;
use std::net::UdpSocket;

#[derive(Resource, Default)]
struct Polled {
    runs: u32,
    socket: Option<UdpSocket>,
}

fn poll(mut polled: ResMut<Polled>) {
    polled.runs += 1;
    if polled.socket.is_none() {
        let socket = UdpSocket::bind("127.0.0.1:PORT").unwrap();
        socket.set_nonblocking(true).unwrap();
        polled.socket = Some(socket);
    }
    let mut bytes = [0u8; 8];
    let got = match polled.socket.as_ref().unwrap().recv_from(&mut bytes) {
        Ok((n, _)) => format!("{n}"),
        Err(e) => format!("{:?}", e.kind()),
    };
    info!("poll {}: {}", polled.runs, got);
}

pub fn plugin(app: &mut App) {
    app.init_resource::<Polled>();
    app.add_systems(Update, poll);
}
"#
        .replace("PORT", &port.to_string()),
    )
    .unwrap();
    let mut editor = Editor::with_config(root.join("config"));
    editor
        .run_line(&format!(":install \"{}\" net", dir.display()))
        .unwrap();
    let mut app = started(editor);
    // Up to its first poll, then ten frames.
    let mut before: Vec<(String, String)> = Vec::new();
    for warm in 0.. {
        if before.iter().any(|(_, t)| t.starts_with("poll 1:")) {
            break;
        }
        assert!(warm < 1000, "{before:?}");
        let (r, l) = frames(&mut app, 1);
        assert!(
            !r.iter().any(|r| matches!(r, ModReport::Failed(_))),
            "{r:?}"
        );
        before.extend(l);
    }
    let (reports, logs) = frames(&mut app, 10);
    let all = format!("{before:?} {reports:?} {logs:?}");
    let polls: Vec<&str> = logs
        .iter()
        .map(|(_, t)| t.as_str())
        .filter(|t| t.starts_with("poll "))
        .collect();
    assert_eq!(polls.len(), 10, "{all}");
    assert!(polls.iter().all(|t| t.ends_with(": WouldBlock")), "{all}");
    assert!(
        !reports.iter().any(|r| matches!(r, ModReport::Failed(_))),
        "{all}"
    );
}

/// Installs the plugin `name` granted `fs` to read its `data` folder
/// (holding `in.txt`, "hello"), with `source` as its `src/lib.ox`: the
/// editor with it installed, and the folder. Then `data/pipe` is made, a
/// FIFO no one writes to yet.
#[cfg(unix)]
fn with_filer(root: &Path, name: &str, source: &str) -> (Editor, PathBuf) {
    let dir = root.join(name);
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::create_dir_all(dir.join("data")).unwrap();
    std::fs::write(dir.join("data/in.txt"), "hello").unwrap();
    std::fs::write(
        dir.join("Oxeon.toml"),
        format!(
            "[package]\nname = \"{name}\"\nkind = \"mod\"\n\n[editor]\napi = 0\n\n[sandbox]\neditor = [\"read\"]\nfs = {{ read = [\"data\"] }}\n"
        ),
    )
    .unwrap();
    std::fs::write(dir.join("src/lib.ox"), source).unwrap();
    let mut editor = Editor::with_config(root.join("config"));
    editor
        .run_line(&format!(":install \"{}\" read fs", dir.display()))
        .unwrap();
    let made = std::process::Command::new("mkfifo")
        .arg(dir.join("data/pipe"))
        .status()
        .unwrap();
    assert!(made.success());
    (editor, dir)
}

/// Writes "hi" to the FIFO in `dir`, on a thread of its own: its open
/// waits for a reader (the plugin's), and frees every open of it waiting
/// for a writer.
#[cfg(unix)]
fn write_fifo(dir: &Path) -> std::thread::JoinHandle<()> {
    let pipe = dir.join("data/pipe");
    std::thread::spawn(move || {
        let mut pipe = std::fs::OpenOptions::new().write(true).open(pipe).unwrap();
        // (Its reader may have gone already.)
        let _ = std::io::Write::write_all(&mut pipe, b"hi");
    })
}

/// Opens the FIFO when `Seen` is 3, logging whether it could. (Reading
/// it then fails: Wasmtime's WASI reads a file at its offset, `pread`,
/// which a FIFO refuses.)
#[cfg(unix)]
const FIFO_READER: &str = r#"use bevy::prelude::*;

#[derive(Resource, Default)]
struct Seen(u32);

fn count(mut seen: ResMut<Seen>) {
    seen.0 += 1;
    info!("count {}", seen.0);
}

fn read(seen: Res<Seen>) {
    if seen.0 == 3 {
        match std::fs::File::open("data/pipe") {
            Ok(_) => info!("pipe: opened"),
            Err(e) => info!("pipe: {:?}", e.kind()),
        }
    }
}

pub fn plugin(app: &mut App) {
    app.init_resource::<Seen>();
    app.add_systems(Update, (count, read.after(count)));
}
"#;

/// A plugin's open of a FIFO no one writes to (which blocks, in rustc's
/// build too) suspends its call: the editor's frames go on. Opened for
/// writing frames later, it opens, as rustc's build does (`pipe: opened`),
/// the wait not counted against its 250 ms time limit.
#[cfg(unix)]
#[test]
fn a_plugins_fifo_open_doesnt_hold_the_frame() {
    let root = folder("fifo-open");
    let (editor, dir) = with_filer(&root, "fifo_reader", FIFO_READER);
    let mut app = started(editor);
    let w = wait_between(
        &mut app,
        "count 3",
        "count 4",
        std::time::Duration::from_secs(1),
    );
    // Still waiting: the plugin's next frame hasn't come.
    let all = format!("{:?} {:?}", w.reports, w.logs);
    assert!(!w.logs.iter().any(|(_, t)| t == "count 4"), "{all}");
    // (Frames went on while the call waited: a loaded CI machine ran 6
    // in that second once, so only a few are asked for.)
    assert!(w.frames.len() >= 3, "{:?} {all}", w.frames);
    let writer = write_fifo(&dir);
    let w2 = wait_between(&mut app, "", "pipe:", std::time::Duration::from_secs(30));
    writer.join().unwrap();
    let all = format!("{all} {:?} {:?}", w2.reports, w2.logs);
    assert!(w2.logs.iter().any(|(_, t)| t == "pipe: opened"), "{all}");
    let slowest = w.frames.iter().chain(&w2.frames).max().copied();
    assert!(slowest.unwrap_or_default() < QUICK, "{slowest:?}: {all}");
    assert!(
        !w2.reports.iter().any(|r| matches!(r, ModReport::Failed(_))),
        "{all}"
    );
}

/// A plugin's file operations that don't wait (reading a file, fifty
/// times) end in the frame that runs them: its call isn't suspended.
#[cfg(unix)]
#[test]
fn a_plugins_file_reads_end_in_their_frame() {
    let root = folder("file-reads");
    let (editor, _dir) = with_filer(
        &root,
        "file_reader",
        r#"use bevy::prelude::*;

fn read() {
    let mut read = 0;
    for _ in 0..50 {
        if std::fs::read_to_string("data/in.txt").unwrap() == "hello" {
            read += 1;
        }
    }
    info!("count");
    info!("read {}", read);
}

pub fn plugin(app: &mut App) {
    app.add_systems(Update, read);
}
"#,
    );
    let mut app = started(editor);
    // Five calls, each in the frame that runs it; a few frames more are
    // allowed (a read past the 2 ms quick path on a loaded machine, its
    // thread starting late, suspends the call to the next frame).
    let (mut reports, mut logs, mut frames_run) = (Vec::new(), Vec::new(), 0);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while logs
        .iter()
        .filter(|(_, t): &&(String, String)| t == "read 50")
        .count()
        < 5
    {
        assert!(std::time::Instant::now() < deadline, "{reports:?} {logs:?}");
        let (r, l) = frames(&mut app, 1);
        reports.extend(r);
        logs.extend(l);
        frames_run += 1;
    }
    let texts: Vec<&str> = logs.iter().map(|(_, t)| t.as_str()).collect();
    // Each call ran whole, the 50 reads in it.
    assert!(
        texts.chunks(2).all(|c| c == ["count", "read 50"]),
        "{reports:?} {logs:?}"
    );
    assert!(
        !reports.iter().any(|r| matches!(r, ModReport::Failed(_))),
        "{reports:?}"
    );
    // (A loaded CI machine suspended ten reads once: 15 frames, and more
    // since. Were the quick path lost, each of the 250 reads would take a
    // frame of its own, so 100 still tells them apart.)
    assert!(frames_run <= 100, "{frames_run} frames: {logs:?}");
}

/// A plugin's open of a FIFO no one writes to ends at its bound (5 s):
/// the call fails with `TimedOut`, no frame held meanwhile. rustc's build
/// waits for a writer; the bound has no rustc counterpart.
#[cfg(unix)]
#[test]
fn a_plugins_fifo_open_times_out_at_its_bound() {
    let root = folder("fifo-bound");
    let (editor, dir) = with_filer(&root, "fifo_waiter", FIFO_READER);
    let mut app = started(editor);
    let started = std::time::Instant::now();
    let mut w = wait_between(
        &mut app,
        "count 3",
        "count 4",
        std::time::Duration::from_secs(30),
    );
    let all = format!("{:?} {:?}", w.reports, w.logs);
    assert!(
        w.reports.iter().any(|r| matches!(
            r,
            ModReport::Failed(f) if f.kind == oxeon::ModFailureKind::TimedOut
        )),
        "{all}"
    );
    let took = started.elapsed();
    assert!(took >= std::time::Duration::from_secs(5), "{took:?}: {all}");
    assert!(took < std::time::Duration::from_secs(9), "{took:?}: {all}");
    w.frames.sort();
    let slowest = w.frames.last().copied().unwrap_or_default();
    assert!(slowest < QUICK, "{slowest:?}: {all}");
    // Its thread, still in the open, ends with a writer.
    write_fifo(&dir).join().unwrap();
}

/// A plugin uninstalled while its call waits in a FIFO's open: the call
/// is dropped, the plugin gone at once, no frame held (the open's thread
/// stays until the machine answers: here a writer).
#[cfg(unix)]
#[test]
fn uninstalling_during_a_blocked_open_frees_the_plugin() {
    let root = folder("fifo-uninstall");
    let (editor, dir) = with_filer(&root, "fifo_leaving", FIFO_READER);
    let mut app = started(editor);
    // Until it logs "count 3" (bound by the clock, not a frame count: a
    // slow start would leave earlier logs to come after the uninstall),
    // then a little longer so its read waits in the open.
    let w = wait_between(&mut app, "", "count 3", std::time::Duration::from_secs(30));
    assert!(w.logs.iter().any(|(_, t)| t == "count 3"), "{:?}", w.logs);
    wait_between(
        &mut app,
        "",
        "count 4",
        std::time::Duration::from_millis(300),
    );
    app.world_mut()
        .resource_mut::<oxeon_editor_app::Core>()
        .editor
        .run_line(":uninstall fifo_leaving")
        .unwrap();
    let mut logs = Vec::new();
    for _ in 0..20 {
        let start = std::time::Instant::now();
        let (_, l) = frames(&mut app, 1);
        assert!(start.elapsed() < QUICK, "{:?}", start.elapsed());
        logs.extend(l);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    // Written to now, the open ends on its thread, but no call is left to
    // go on: nothing is read or logged.
    write_fifo(&dir).join().unwrap();
    for _ in 0..20 {
        let (_, l) = frames(&mut app, 1);
        logs.extend(l);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(logs.is_empty(), "{logs:?}");
}

/// An observer's file operation (an open of a FIFO no one writes to)
/// suspends its call as a system's does: the frames go on, and opened
/// for writing frames later, the observer goes on, as rustc's build does
/// (`pipe: opened`).
#[cfg(unix)]
#[test]
fn an_observers_file_op_doesnt_hold_the_frame() {
    let root = folder("fifo-observer");
    let (editor, dir) = with_filer(
        &root,
        "fifo_observer",
        r#"use bevy::prelude::*;

fn heard(_e: On<editor::ThemeChanged>) {
    match std::fs::File::open("data/pipe") {
        Ok(_) => info!("pipe: opened"),
        Err(e) => info!("pipe: {:?}", e.kind()),
    }
}

pub fn plugin(app: &mut App) {
    app.add_observer(heard);
}
"#,
    );
    let mut app = started(editor);
    frames(&mut app, 2);
    retheme(&mut app, "mine.fifo");
    let mut logs = Vec::new();
    for _ in 0..20 {
        let start = std::time::Instant::now();
        let (r, l) = frames(&mut app, 1);
        assert!(start.elapsed() < QUICK, "{:?} {r:?}", start.elapsed());
        logs.extend(l);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(logs.is_empty(), "{logs:?}");
    let writer = write_fifo(&dir);
    let w = wait_between(&mut app, "", "pipe:", std::time::Duration::from_secs(30));
    writer.join().unwrap();
    let all = format!("{:?} {:?}", w.reports, w.logs);
    assert!(w.logs.iter().any(|(_, t)| t == "pipe: opened"), "{all}");
    assert!(
        !w.reports.iter().any(|r| matches!(r, ModReport::Failed(_))),
        "{all}"
    );
}

/// The test certificates (`crates/oxeon-cli/tests/tls`): `localhost.pem`,
/// for `localhost` and `127.0.0.1`, signed by `ca.pem`.
fn tls_file(name: &str) -> Vec<u8> {
    std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../crates/oxeon-cli/tests/tls")
            .join(name),
    )
    .unwrap()
}

/// The test certificate's server settings.
fn server_config() -> std::sync::Arc<rustls::ServerConfig> {
    use rustls::pki_types::pem::PemObject;
    let certs = rustls::pki_types::CertificateDer::pem_slice_iter(&tls_file("localhost.pem"))
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    let key = rustls::pki_types::PrivateKeyDer::from_pem_slice(&tls_file("localhost.key")).unwrap();
    let provider = std::sync::Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .unwrap();
    std::sync::Arc::new(config)
}

/// An HTTPS server with the test certificate, each connection on a thread
/// of its own: it waits `slow` before the handshake and again before
/// answering a request with `HTTP/1.1 200 OK` and `hello`, then says it's
/// done (`close_notify`) and sends on the channel whether the client said
/// so too, as `TlsStream::shutdown` does. Its port.
fn https_server(slow: std::time::Duration) -> (u16, std::sync::mpsc::Receiver<bool>) {
    use std::io::{Read, Write};
    let config = server_config();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (send, closed) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for tcp in listener.incoming() {
            let Ok(tcp) = tcp else { continue };
            let (config, send) = (config.clone(), send.clone());
            // A client that won't trust the certificate hangs up
            // mid-handshake.
            std::thread::spawn(move || {
                std::thread::sleep(slow);
                let conn = rustls::ServerConnection::new(config).unwrap();
                let mut stream = rustls::StreamOwned::new(conn, tcp);
                let mut request = Vec::new();
                let mut buf = [0u8; 1024];
                while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                    match stream.read(&mut buf) {
                        Ok(0) | Err(_) => return,
                        Ok(n) => request.extend_from_slice(&buf[..n]),
                    }
                }
                std::thread::sleep(slow);
                let _ = stream.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 5\r\n\r\nhello");
                stream.conn.send_close_notify();
                let _ = stream.flush();
                let _ = send.send(matches!(stream.read(&mut buf), Ok(0)));
            });
        }
    });
    (port, closed)
}

/// A plugin speaking HTTPS with the server on `PORT` at its third frame,
/// and again at its fourth and fifth, `localhost` checked against the test
/// CA (`trust`) or Mozilla's roots alone, or asking to accept any
/// certificate (`lenient`), as `CASES` lists them: `tls N: <status line>`
/// or `tls N failed: <why>` once each call ends.
const TLS_CLIENT: &str = r#"use bevy::prelude::*;
use std::io::{Read, Write};

#[derive(Resource, Default)]
struct Seen(u32);

fn count(mut seen: ResMut<Seen>) {
    seen.0 += 1;
    info!("count {}", seen.0);
}

const CA: &str = "CA_PEM";

fn fetch(trust: bool, lenient: bool) -> Result<String, String> {
    let tcp = std::net::TcpStream::connect("127.0.0.1:PORT")
        .map_err(|e| format!("connect: {:?}", e.kind()))?;
    let mut builder = native_tls::TlsConnector::builder();
    if trust {
        let ca = native_tls::Certificate::from_pem(CA.as_bytes()).map_err(|e| e.to_string())?;
        builder.add_root_certificate(ca);
    }
    if lenient {
        builder.danger_accept_invalid_certs(true);
    }
    let connector = builder.build().map_err(|e| e.to_string())?;
    let mut tls = connector.connect("localhost", tcp).map_err(|e| e.to_string())?;
    tls.write_all(b"GET /ok HTTP/1.1\r\nHost: localhost\r\n\r\n")
        .map_err(|e| format!("write: {:?}", e.kind()))?;
    tls.flush().map_err(|e| format!("flush: {:?}", e.kind()))?;
    let mut got = Vec::new();
    tls.read_to_end(&mut got).map_err(|e| format!("read: {:?}", e.kind()))?;
    tls.shutdown().map_err(|e| format!("shutdown: {:?}", e.kind()))?;
    let text = String::from_utf8_lossy(&got).to_string();
    Ok(text.lines().next().unwrap_or("").to_string())
}

fn tls(seen: Res<Seen>) {
    let cases: [(u32, bool, bool); CASES_LEN] = CASES;
    for (at, trust, lenient) in cases {
        if seen.0 == at {
            match fetch(trust, lenient) {
                Ok(line) => info!("tls {}: {}", at, line),
                Err(e) => info!("tls {} failed: {}", at, e),
            }
        }
    }
}

pub fn plugin(app: &mut App) {
    app.init_resource::<Seen>();
    app.add_systems(Update, (count, tls.after(count)));
}
"#;

/// [`TLS_CLIENT`] with `cases` (frame, trust, lenient), connecting to
/// `port`: the editor with it installed, granted `net`.
fn with_tls_client(root: &Path, name: &str, port: u16, cases: &[(u32, bool, bool)]) -> Editor {
    let list: Vec<String> = cases
        .iter()
        .map(|(at, trust, lenient)| format!("({at}, {trust}, {lenient})"))
        .collect();
    let source = TLS_CLIENT
        .replace("CA_PEM", &String::from_utf8(tls_file("ca.pem")).unwrap())
        .replace("CASES_LEN", &cases.len().to_string())
        .replace("CASES", &format!("[{}]", list.join(", ")));
    with_netter(root, name, port, &source)
}

/// A plugin granted `net` speaks TLS (`native_tls`) over a connection it
/// opened, and its waits are on its machine thread: the handshake with a
/// server that waits 1.5 s first, and the read of an answer that comes 1.5
/// s after the request, leave the editor's frames going on; the call then
/// goes on with the answer, and its `shutdown` says it's done, as rustc's
/// build of the same code with the `native-tls` crate does.
#[test]
fn a_plugins_tls_doesnt_hold_the_frame() {
    let root = folder("tls-slow");
    let (port, closed) = https_server(std::time::Duration::from_millis(1500));
    let mut app = started(with_tls_client(
        &root,
        "tls_slow",
        port,
        &[(3, true, false)],
    ));
    let started = std::time::Instant::now();
    let w = wait_between(
        &mut app,
        "count 3",
        "tls 3",
        std::time::Duration::from_secs(30),
    );
    let all = format!("{:?} {:?}", w.reports, w.logs);
    let texts: Vec<&str> = w.logs.iter().map(|(_, t)| t.as_str()).collect();
    assert!(texts.contains(&"tls 3: HTTP/1.1 200 OK"), "{all}");
    assert!(
        started.elapsed() >= std::time::Duration::from_secs(3),
        "{all}"
    );
    assert!(w.frames.len() >= 10, "{:?} {all}", w.frames);
    let slowest = w.frames.iter().max().copied().unwrap_or_default();
    assert!(slowest < QUICK, "{slowest:?}: {all}");
    assert!(
        !w.reports.iter().any(|r| matches!(r, ModReport::Failed(_))),
        "{all}"
    );
    assert_eq!(
        closed.recv_timeout(std::time::Duration::from_secs(5)),
        Ok(true),
        "the plugin's close_notify"
    );
}

/// A plugin's TLS always checks the server's certificate: one no root it
/// trusts signed fails the handshake, with rustls's reason, as a program's
/// does; asking to accept any certificate (`danger_accept_invalid_certs`)
/// is refused, where a program's is let through as `native-tls` does; and
/// the plugin goes on, trusting the test CA the third time.
#[test]
fn a_plugins_tls_checks_the_certificate() {
    let root = folder("tls-checked");
    let (port, _) = https_server(std::time::Duration::ZERO);
    let mut app = started(with_tls_client(
        &root,
        "tls_checked",
        port,
        &[(3, false, false), (4, true, true), (5, true, false)],
    ));
    let w = wait_between(
        &mut app,
        "count 3",
        "tls 5",
        std::time::Duration::from_secs(30),
    );
    let all = format!("{:?} {:?}", w.reports, w.logs);
    let line = |at: &str| {
        w.logs
            .iter()
            .map(|(_, t)| t.as_str())
            .find(|t| t.starts_with(at))
            .unwrap_or_else(|| panic!("{at}: {all}"))
            .to_owned()
    };
    assert_eq!(
        line("tls 3"),
        "tls 3 failed: invalid peer certificate: UnknownIssuer",
        "{all}"
    );
    assert_eq!(
        line("tls 4"),
        "tls 4 failed: an editor plugin's TLS always checks the server's certificate and name: `danger_accept_invalid_certs` and `danger_accept_invalid_hostnames` aren't available to plugins",
        "{all}"
    );
    assert_eq!(line("tls 5"), "tls 5: HTTP/1.1 200 OK", "{all}");
}

/// How much [`UPLOAD`] sends: more than a loopback connection's buffers
/// hold, so its writes wait for the server to read.
const UPLOADED: usize = 16 << 20;

/// A plugin sending [`UPLOADED`] bytes (each 7) over TLS at its third
/// frame, 64 KiB a `write_all`, then reading the answer: `upload: <it>`.
const UPLOAD: &str = r#"use bevy::prelude::*;
use std::io::{Read, Write};

#[derive(Resource, Default)]
struct Seen(u32);

fn count(mut seen: ResMut<Seen>) {
    seen.0 += 1;
    info!("count {}", seen.0);
}

const CA: &str = "CA_PEM";

fn upload() -> Result<String, String> {
    let tcp = std::net::TcpStream::connect("127.0.0.1:PORT")
        .map_err(|e| format!("connect: {:?}", e.kind()))?;
    let mut builder = native_tls::TlsConnector::builder();
    let ca = native_tls::Certificate::from_pem(CA.as_bytes()).map_err(|e| e.to_string())?;
    builder.add_root_certificate(ca);
    let connector = builder.build().map_err(|e| e.to_string())?;
    let mut tls = connector.connect("localhost", tcp).map_err(|e| e.to_string())?;
    let chunk = vec![7u8; 65536];
    let mut sent = 0;
    while sent < UPLOADED {
        tls.write_all(&chunk).map_err(|e| format!("write: {:?}", e.kind()))?;
        sent += chunk.len();
    }
    tls.flush().map_err(|e| format!("flush: {:?}", e.kind()))?;
    let mut got = String::new();
    tls.read_to_string(&mut got).map_err(|e| format!("read: {:?}", e.kind()))?;
    Ok(got)
}

fn send(seen: Res<Seen>) {
    if seen.0 == 3 {
        match upload() {
            Ok(got) => info!("upload: {}", got),
            Err(e) => info!("upload failed: {}", e),
        }
    }
}

pub fn plugin(app: &mut App) {
    app.init_resource::<Seen>();
    app.add_systems(Update, (count, send.after(count)));
}
"#;

/// A plugin's TLS writes that wait for the server to read (it starts 1.5
/// s after the handshake) wait on its machine thread, the frames going
/// on; and every byte arrives once, in order: a write tried at once whose
/// bytes TLS took but couldn't send yet sends them later rather than
/// taking them again. The server answers how many bytes of 7 it read
/// (`upload: got 16777216`, as in rustc's build).
#[test]
fn a_plugins_tls_writes_dont_hold_the_frame() {
    use std::io::{Read, Write};
    let root = folder("tls-upload");
    let config = server_config();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        let Ok((tcp, _)) = listener.accept() else {
            return;
        };
        let conn = rustls::ServerConnection::new(config).unwrap();
        let mut stream = rustls::StreamOwned::new(conn, tcp);
        let mut first = [0u8; 1];
        // (The handshake, then the first byte.)
        if stream.read_exact(&mut first).is_err() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(1500));
        let (mut got, mut sevens) = (1, first[0] == 7);
        let mut buf = vec![0u8; 1 << 16];
        while got < UPLOADED {
            match stream.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    sevens &= buf[..n].iter().all(|b| *b == 7);
                    got += n;
                }
            }
        }
        let answer = if sevens {
            format!("got {got}")
        } else {
            "not all 7".to_owned()
        };
        let _ = stream.write_all(answer.as_bytes());
        stream.conn.send_close_notify();
        let _ = stream.flush();
        std::thread::sleep(std::time::Duration::from_secs(5));
    });
    let source = UPLOAD
        .replace("CA_PEM", &String::from_utf8(tls_file("ca.pem")).unwrap())
        .replace("UPLOADED", &UPLOADED.to_string());
    let mut app = started(with_netter(&root, "tls_upload", port, &source));
    let started = std::time::Instant::now();
    let w = wait_between(
        &mut app,
        "count 3",
        "upload",
        std::time::Duration::from_secs(30),
    );
    let all = format!("{:?} {:?}", w.reports, w.logs);
    let texts: Vec<&str> = w.logs.iter().map(|(_, t)| t.as_str()).collect();
    assert!(
        texts.contains(&format!("upload: got {UPLOADED}").as_str()),
        "{all}"
    );
    assert!(
        started.elapsed() >= std::time::Duration::from_millis(1500),
        "{all}"
    );
    let slowest = w.frames.iter().max().copied().unwrap_or_default();
    assert!(slowest < QUICK, "{slowest:?}: {all}");
    assert!(
        !w.reports.iter().any(|r| matches!(r, ModReport::Failed(_))),
        "{all}"
    );
}

/// A handshake with a server that never answers waits on the plugin's
/// machine thread, the frames going on, and fails at the plugin's bound
/// (`MACHINE_WAIT`, 5 s) with `TimedOut`'s message; the call goes on with
/// the error. rustc's build waits for the server; the editor's bound has
/// no rustc counterpart.
#[test]
fn a_stalled_tls_handshake_times_out_at_its_bound() {
    let root = folder("tls-stalled");
    let (port, accepted) = listener();
    std::thread::spawn(move || {
        let kept: Vec<_> = accepted.iter().collect();
        drop(kept);
    });
    let mut app = started(with_tls_client(
        &root,
        "tls_stalled",
        port,
        &[(3, true, false)],
    ));
    let started = std::time::Instant::now();
    let w = wait_between(
        &mut app,
        "count 3",
        "tls 3",
        std::time::Duration::from_secs(30),
    );
    let all = format!("{:?} {:?}", w.reports, w.logs);
    // (`Connection timed out (os error 110)` on Linux, WSAETIMEDOUT's "did
    // not properly respond after a period of time" on Windows: the message
    // is the system's, as rustc's build gives it.)
    assert!(
        w.logs.iter().any(|(_, t)| t.starts_with("tls 3 failed: ")
            && (t.to_lowercase().contains("timed out") || t.contains("after a period of time"))),
        "{all}"
    );
    let took = started.elapsed();
    assert!(
        took >= std::time::Duration::from_millis(4500) && took < std::time::Duration::from_secs(15),
        "{took:?}: {all}"
    );
    let slowest = w.frames.iter().max().copied().unwrap_or_default();
    assert!(slowest < QUICK, "{slowest:?}: {all}");
    assert!(
        !w.reports.iter().any(|r| matches!(r, ModReport::Failed(_))),
        "{all}"
    );
}

/// Uninstalling a plugin in the middle of a TLS handshake ends the wait
/// at once and lets the connection go: the server sees it closed well
/// before the 5 s bound.
#[cfg(unix)]
#[test]
fn uninstalling_during_a_tls_handshake_frees_the_plugin() {
    let root = folder("tls-uninstall");
    let (port, accepted) = listener();
    let mut app = started(with_tls_client(
        &root,
        "tls_leaving",
        port,
        &[(3, true, false)],
    ));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let mut logs = Vec::new();
    // (A call's logs come when it ends: `count 3` is the frame it starts.)
    while !logs.iter().any(|(_, t): &(String, String)| t == "count 3") {
        logs.extend(frames(&mut app, 1).1);
        assert!(std::time::Instant::now() < deadline, "{logs:?}");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let mut peer = accepted
        .recv_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    peer.set_nonblocking(true).unwrap();
    let (reports, more) = frames(&mut app, 3);
    logs.extend(more);
    assert!(
        !logs.iter().any(|(_, t)| t.starts_with("tls 3")),
        "{logs:?}"
    );
    assert!(
        !reports.iter().any(|r| matches!(r, ModReport::Failed(_))),
        "{reports:?}"
    );
    app.world_mut()
        .resource_mut::<oxeon_editor_app::Core>()
        .editor
        .run_line(":uninstall tls_leaving")
        .unwrap();
    let uninstalled = std::time::Instant::now();
    loop {
        let start = std::time::Instant::now();
        frames(&mut app, 1);
        assert!(
            start.elapsed() < QUICK,
            "a slow frame: {:?}",
            start.elapsed()
        );
        // (The client's hello comes first.)
        match std::io::Read::read(&mut peer, &mut [0u8; 4096]) {
            Ok(0) => break,
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
            Err(_) => break,
        }
        assert!(
            uninstalled.elapsed() < std::time::Duration::from_secs(3),
            "the connection is still open"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

/// Installed without approving `net`, a plugin naming `native_tls` is a
/// mod like any other: it doesn't compile.
#[test]
fn a_plugin_not_granted_net_is_refused_tls() {
    let root = folder("tls-no-net");
    let dir = root.join("tls_refused");
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(
        dir.join("Oxeon.toml"),
        "[package]\nname = \"tls_refused\"\nkind = \"mod\"\n\n[editor]\napi = 0\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("src/lib.ox"),
        r#"use bevy::prelude::*;

fn tick() {
    if native_tls::TlsConnector::new().is_ok() {
        info!("built");
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Update, tick);
}
"#,
    )
    .unwrap();
    let mut editor = Editor::with_config(root.join("config"));
    editor
        .run_line(&format!(":install \"{}\"", dir.display()))
        .unwrap();
    let (_, reports, logs) = run(editor, 4);
    let errors = reports
        .iter()
        .find_map(|r| match r {
            ModReport::CompileFailed { name, errors, .. } if name == "tls_refused" => Some(errors),
            _ => None,
        })
        .unwrap_or_else(|| panic!("{reports:?}"));
    assert!(
        errors
            .iter()
            .any(|e| e.contains("`native_tls` isn't available to mods")),
        "{errors:?}"
    );
    assert!(logs.is_empty(), "{logs:?}");
}
