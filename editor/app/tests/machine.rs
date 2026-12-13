//! Plugins with the machine's grants (docs/EDITOR.md, "Grants"): one
//! approved `fs` reads and writes its folders, and only those (never
//! `Plugins.lock`), and still makes the editor's calls; the same plugin
//! without the approval doesn't compile, as every mod is refused the
//! operating system.

use std::path::{Path, PathBuf};

use bevy_app::App;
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

    let (refused, reports, logs) = run(editor, 4);
    assert!(refused.is_empty(), "{refused:?}");
    assert!(
        reports
            .iter()
            .any(|r| matches!(r, ModReport::Loaded { name, .. } if name == "files")),
        "{reports:?}"
    );
    for line in [
        "read hello",
        "write out: ok",
        "write data: refused",
        "write up: refused",
        "write lock: refused",
        "read lock: refused",
        "write absolute: refused",
        "editor: ok",
    ] {
        assert!(logs.iter().any(|l| l == line), "{line}: {logs:?}");
    }
    assert_eq!(
        std::fs::read_to_string(dir.join("out/seen.txt")).unwrap(),
        "seen"
    );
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

    let (refused, reports, logs) = run(editor, 2);
    assert!(refused.is_empty(), "{refused:?}");
    for line in ["connect: ok", "other: refused", "git: true", "sh: refused"] {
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
    let (reports, logs) = frames(&mut app, 2);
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
    let (_, logs) = frames(&mut app, 2);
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
    let mut app = started(editor);
    let (reports, logs) = frames(&mut app, 2);
    let real = std::fs::canonicalize(&dir).unwrap();
    for line in [
        "editor port: PermissionDenied".to_owned(),
        "any port: ok".to_owned(),
        format!("child: {}\ndone", real.display()),
    ] {
        assert!(
            logs.iter().any(|(_, l)| *l == line),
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

/// A plugin's wait that would outlast its call's time limit
/// (`CALL_TIME_LIMIT`, 250 ms) ends with the call, at the limit: the frame
/// isn't held for `MACHINE_WAIT` (5 s). The call fails as one running too
/// long does (`TimedOut`, the system disabled). rustc's build of the same
/// program waits the 10 s and prints `child: true`; the editor's bound has
/// no rustc counterpart.
#[cfg(unix)]
#[test]
fn a_wait_past_the_call_limit_fails_within_it() {
    let root = folder("call-limit");
    let dir = root.join("waiter");
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(
        dir.join("Oxeon.toml"),
        "[package]\nname = \"waiter\"\nkind = \"mod\"\n\n[editor]\napi = 0\n\n[sandbox]\nprocess = [\"sleep\"]\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("src/lib.ox"),
        r#"use bevy::prelude::*;

#[derive(Resource, Default)]
struct Seen(u32);

fn count(mut seen: ResMut<Seen>) {
    seen.0 += 1;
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
    )
    .unwrap();
    let mut editor = Editor::with_config(root.join("config"));
    editor
        .run_line(&format!(":install \"{}\" process", dir.display()))
        .unwrap();
    let mut app = started(editor);
    let (mut reports, mut logs) = (Vec::new(), Vec::new());
    let mut waited = None;
    for _ in 0..20 {
        let start = std::time::Instant::now();
        let (r, l) = frames(&mut app, 1);
        if l.iter().any(|(_, l)| l == "waiting") {
            waited = Some(start.elapsed());
        }
        reports.extend(r);
        logs.extend(l);
        if waited.is_some() {
            break;
        }
    }
    let waited = waited.unwrap_or_else(|| panic!("never waited: {reports:?} {logs:?}"));
    // One call of 250 ms, with room for a slow machine; before, 5 s.
    assert!(
        waited < std::time::Duration::from_secs(2),
        "{waited:?}: {reports:?} {logs:?}"
    );
    let timed_out: Vec<_> = reports
        .iter()
        .filter_map(|r| match r {
            ModReport::Failed(f) if f.kind == oxeon::ModFailureKind::TimedOut => {
                Some(f.system.as_str())
            }
            _ => None,
        })
        .collect();
    assert!(
        timed_out.iter().any(|s| s.contains("child")),
        "{reports:?} {logs:?}"
    );
    // The call ends there: it never goes on to see the wait's error.
    assert!(
        !logs.iter().any(|(_, l)| l.starts_with("child:")),
        "{logs:?}"
    );
}
