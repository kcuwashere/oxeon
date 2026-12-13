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
