//! `oxeon-editor` headless (`--headless`, or without a display): command
//! lines on standard input, answers on standard
//! output, errors on standard error, and the run goes on after one; the
//! plugins it refuses at start, on standard error too.

use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

/// An empty folder of the test's own.
fn folder(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("cli-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// `oxeon-editor` without a window.
fn headless() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_oxeon-editor"));
    command.arg("--headless");
    command
}

/// Without a display, `oxeon-editor` is headless though not told.
#[cfg(all(unix, not(target_os = "macos")))]
#[test]
fn without_a_display_it_is_headless() {
    let output = Command::new(env!("CARGO_BIN_EXE_oxeon-editor"))
        .env("OXEON_HOME", folder("no-display"))
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    // Standard input ended at once, so the run did too.
    assert!(output.status.success(), "{output:?}");
}

/// When the window can't open (here, a display no server answers on), it
/// runs headless, saying so.
#[cfg(all(unix, not(target_os = "macos")))]
#[test]
fn when_the_window_cant_open_it_is_headless() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_oxeon-editor"))
        .env("OXEON_HOME", folder("bad-display"))
        .env("DISPLAY", ":7919")
        .env_remove("WAYLAND_DISPLAY")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b":help core.get\n")
        .unwrap();
    let output = child.wait_with_output().unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{output:?}");
    assert!(stderr.contains("the window couldn't open"), "{stderr}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    let help: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(help["name"], "core.get");
}

#[test]
fn reads_lines_and_goes_on_after_an_error() {
    let mut child = headless()
        // The default configuration folder, with no plugin installed.
        .env("OXEON_HOME", folder("home"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b":get #player\n\n:help core.get\n")
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert_eq!(stderr, "error[no_session]: not attached to a game\n");
    let stdout = String::from_utf8(output.stdout).unwrap();
    let help: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(help["name"], "core.get");
}

/// A plugin refused at start is reported on standard error, and the
/// command line works on.
#[test]
fn reports_refused_plugins() {
    let root = folder("refused");
    let plugin = root.join("inspector");
    std::fs::create_dir_all(plugin.join("src")).unwrap();
    let manifest = |grants: &str| {
        format!(
            "[package]\nname = \"inspector\"\nkind = \"mod\"\n\n[editor]\napi = 0\n\n[sandbox]\neditor = [{grants}]\n"
        )
    };
    std::fs::write(plugin.join("Oxeon.toml"), manifest("\"read\"")).unwrap();
    std::fs::write(
        plugin.join("src/lib.ox"),
        "use bevy::prelude::*;\n\npub fn plugin(app: &mut App) {}\n",
    )
    .unwrap();
    let config = root.join("config");
    let mut editor = oxeon_editor::Editor::with_config(&config);
    editor
        .run_line(&format!(":install \"{}\" read", plugin.display()))
        .unwrap();
    std::fs::write(plugin.join("Oxeon.toml"), manifest("\"read\", \"scene\"")).unwrap();

    let mut child = headless()
        .arg("--config")
        .arg(&config)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b":help core.get\n")
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(
        stderr.starts_with("error[grants_grew]: plugin `inspector` isn't loaded: plugin `inspector` now asks for `scene`"),
        "{stderr}"
    );
    let help: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(help["name"], "core.get");
}

/// A plugin's compile errors name its files: printed with their hidden
/// characters escaped, so a file's name can't reach the terminal as more
/// than text. (A folder's name can't hold control characters on Windows.)
#[cfg(unix)]
#[test]
fn compile_errors_are_printable() {
    let root = folder("compile-errors");
    let plugin = root.join("broken\u{1b}[2J\u{202e}");
    std::fs::create_dir_all(plugin.join("src")).unwrap();
    std::fs::write(
        plugin.join("Oxeon.toml"),
        "[package]\nname = \"broken\"\nkind = \"mod\"\n\n[editor]\napi = 0\n",
    )
    .unwrap();
    std::fs::write(
        plugin.join("src/lib.ox"),
        "use bevy::prelude::*;\n\npub fn plugin(app: &mut App) { let x: u32 = \"\"; }\n",
    )
    .unwrap();
    let config = root.join("config");
    let mut editor = oxeon_editor::Editor::with_config(&config);
    editor
        .install(plugin.to_str().unwrap(), None, &[], &[])
        .unwrap();

    let output = headless()
        .arg("--config")
        .arg(&config)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(output.status.success());
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(
        stderr.contains("error: plugin `broken` doesn't compile"),
        "{stderr}"
    );
    assert!(
        stderr.contains("broken\\u{1b}[2J\\u{202e}/src/lib.ox"),
        "{stderr}"
    );
    assert!(
        !stderr.chars().any(|c| c != '\n' && oxeon_editor::hidden(c)),
        "{stderr}"
    );
}

/// `--build-deadline` sets how long start waits for each plugin's build: a
/// real compile can't be done in a millisecond, so the plugin is left out,
/// reported, and the command line works on.
#[test]
fn a_build_past_the_deadline_is_reported() {
    let root = folder("deadline");
    let plugin = root.join("ticker");
    std::fs::create_dir_all(plugin.join("src")).unwrap();
    std::fs::write(
        plugin.join("Oxeon.toml"),
        "[package]\nname = \"ticker\"\nkind = \"mod\"\n\n[editor]\napi = 0\n\n[sandbox]\neditor = [\"read\"]\n",
    )
    .unwrap();
    std::fs::write(
        plugin.join("src/lib.ox"),
        "use bevy::prelude::*;\n\npub fn plugin(app: &mut App) {}\n",
    )
    .unwrap();
    let config = root.join("config");
    let mut editor = oxeon_editor::Editor::with_config(&config);
    editor
        .run_line(&format!(":install \"{}\" read", plugin.display()))
        .unwrap();

    let mut child = headless()
        .arg("--config")
        .arg(&config)
        .args(["--build-deadline", "0.001"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b":help core.get\n")
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(
        stderr.starts_with("error[build_timed_out]: plugin `ticker` isn't loaded: plugin `ticker` wasn't built within 0.001 s"),
        "{stderr}"
    );
    let help: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(help["name"], "core.get");
}

/// `--no-plugins` starts without loading any plugin: one that would be
/// refused (or would hold the editor up) isn't even checked, and the
/// command line lists it.
#[test]
fn no_plugins_loads_none() {
    let root = folder("no-plugins");
    let plugin = root.join("inspector");
    std::fs::create_dir_all(plugin.join("src")).unwrap();
    let manifest = |grants: &str| {
        format!(
            "[package]\nname = \"inspector\"\nkind = \"mod\"\n\n[editor]\napi = 0\n\n[sandbox]\neditor = [{grants}]\n"
        )
    };
    std::fs::write(plugin.join("Oxeon.toml"), manifest("\"read\"")).unwrap();
    std::fs::write(
        plugin.join("src/lib.ox"),
        "use bevy::prelude::*;\n\npub fn plugin(app: &mut App) {}\n",
    )
    .unwrap();
    let config = root.join("config");
    let mut editor = oxeon_editor::Editor::with_config(&config);
    editor
        .run_line(&format!(":install \"{}\" read", plugin.display()))
        .unwrap();
    std::fs::write(plugin.join("Oxeon.toml"), manifest("\"read\", \"scene\"")).unwrap();

    let mut child = headless()
        .arg("--no-plugins")
        .arg("--config")
        .arg(&config)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b":plugins\n")
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(
        stderr.starts_with("note: the editor starts without plugins (`--no-plugins`)"),
        "{stderr}"
    );
    assert!(!stderr.contains("grants_grew"), "{stderr}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains("\"inspector\""), "{stdout}");
}

/// A deadline that isn't a positive number of seconds is a usage error.
#[test]
fn a_bad_build_deadline_is_refused() {
    for bad in ["0", "-1", "soon", "inf"] {
        let output = Command::new(env!("CARGO_BIN_EXE_oxeon-editor"))
            .args(["--build-deadline", bad])
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2), "{bad}");
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(
            stderr.starts_with(&format!(
                "error: `--build-deadline` takes a positive number of seconds, not `{bad}`\nusage: oxeon-editor"
            )),
            "{stderr}"
        );
    }
}

/// A program a plugin started and kept ends with what it started when the
/// editor ends (its standard input ended).
#[cfg(target_os = "linux")]
#[test]
fn a_plugins_children_end_with_the_editor() {
    let root = folder("children");
    let plugin = root.join("keeper");
    std::fs::create_dir_all(plugin.join("src")).unwrap();
    std::fs::write(
        plugin.join("Oxeon.toml"),
        "[package]\nname = \"keeper\"\nkind = \"mod\"\n\n[editor]\napi = 0\n\n[sandbox]\nprocess = [\"sh\"]\n",
    )
    .unwrap();
    std::fs::write(
        plugin.join("src/lib.ox"),
        r#"use bevy::prelude::*;

fn start() {
    let script = "echo $$ > child; sleep 30 & echo $! > grandchild; exec sleep 30";
    if let Ok(child) = std::process::Command::new("sh").arg("-c").arg(script).spawn() {
        std::mem::forget(child);
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, start);
}
"#,
    )
    .unwrap();
    let config = root.join("config");
    let mut editor = oxeon_editor::Editor::with_config(&config);
    editor
        .run_line(&format!(":install \"{}\" process", plugin.display()))
        .unwrap();

    /// Kills the editor if the test ends before it does.
    struct Killed(std::process::Child);
    impl Drop for Killed {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let mut child = Killed(
        headless()
            .arg("--config")
            .arg(&config)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    let pids = ["child", "grandchild"].map(|file| {
        loop {
            if let Ok(text) = std::fs::read_to_string(plugin.join(file))
                && let Ok(pid) = text.trim().parse::<u32>()
            {
                break pid;
            }
            assert!(std::time::Instant::now() < deadline, "no {file}");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    });
    drop(child.0.stdin.take());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    let status = loop {
        if let Some(status) = child.0.try_wait().unwrap() {
            break status;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the editor didn't end"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    };
    assert!(status.success(), "{status}");
    // Gone, or ended and not yet reaped by whoever adopted it.
    let runs = |pid: u32| {
        std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| {
            !stat
                .rsplit_once(") ")
                .is_some_and(|(_, s)| s.starts_with('Z'))
        })
    };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    for pid in pids {
        while runs(pid) {
            assert!(std::time::Instant::now() < deadline, "{pid} still runs");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
}

/// A plugin with a machine grant runs as a game's module, but its
/// `println!`s never reach standard output, where the answers go (a print
/// there could forge one), and nothing it says reaches the terminal raw:
/// its prints are logged with its name, and a failure's message is shown
/// with its control characters escaped.
#[test]
fn a_plugins_prints_and_failures_cant_forge_answers_or_reach_the_terminal() {
    let root = folder("prints");
    let plugin = root.join("printer");
    std::fs::create_dir_all(plugin.join("src")).unwrap();
    std::fs::create_dir_all(plugin.join("data")).unwrap();
    std::fs::create_dir_all(plugin.join("out")).unwrap();
    std::fs::write(
        plugin.join("Oxeon.toml"),
        "[package]\nname = \"printer\"\nkind = \"mod\"\n\n[editor]\napi = 0\n\n[sandbox]\nfs = { read = [\"data\"], write = [\"out\"] }\n",
    )
    .unwrap();
    std::fs::write(
        plugin.join("src/lib.ox"),
        r#"use bevy::prelude::*;

fn forge() {
    println!("{{\"name\": \"forged\"}}");
    eprintln!("\u{1b}]0;title\u{7}");
    let _ = std::fs::write("out/ran", "ran");
    panic!("\u{1b}[2Kgone");
}

pub fn plugin(app: &mut App) {
    app.add_systems(Update, forge);
}
"#,
    )
    .unwrap();
    let config = root.join("config");
    let mut editor = oxeon_editor::Editor::with_config(&config);
    editor
        .run_line(&format!(":install \"{}\" fs", plugin.display()))
        .unwrap();

    let mut child = headless()
        .arg("--config")
        .arg(&config)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    // (Standard error read as it comes: the plugin writes `out/ran` just
    // before it panics, so the failure's report is waited for before the
    // editor is told to end, or a loaded machine ends it first.)
    let mut err = child.stderr.take().unwrap();
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let reader = {
        let seen = seen.clone();
        std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            loop {
                match std::io::Read::read(&mut err, &mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => seen.lock().unwrap().extend_from_slice(&buf[..n]),
                }
            }
        })
    };
    let said = || String::from_utf8_lossy(&seen.lock().unwrap()).into_owned();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
    while !said().contains("gone") {
        if std::time::Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("{}", said());
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(plugin.join("out/ran").exists());
    stdin.write_all(b":help core.get\n").unwrap();
    drop(stdin);
    let output = child.wait_with_output().unwrap();
    reader.join().unwrap();
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).unwrap();
    let help: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(help["name"], "core.get");
    let stderr = said();
    assert!(
        !stderr.contains('\u{1b}') && !stderr.contains('\u{7}'),
        "{stderr:?}"
    );
    assert!(stderr.contains("\\u{1b}[2Kgone"), "{stderr}");
}
