//! `oxeon-editor`: the editor's app, which loads the installed plugins at
//! start (a refused one is reported on standard error), in a window: the
//! docks and their panels, the centre with the command line's lines and
//! answers, and the command line taking keys. It stops when the window
//! closes.
//!
//! `--no-plugins` starts it without loading any plugin: the way back in
//! when one holds up or breaks the editor.
//!
//! Headless (`--headless`; without a display: neither `WAYLAND_DISPLAY`
//! nor `DISPLAY` set on Linux and the BSDs; or when the window can't
//! open), its command line is standard input: one command per line, each
//! answer as JSON on standard output (an error on standard error, and the
//! run goes on). It stops when standard input ends. Over SSH and in CI,
//! pass `--headless`: on macOS and Windows the editor can't tell there's
//! no display before trying to open the window.

use std::io::{BufRead, Write};
use std::panic::AssertUnwindSafe;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::Duration;

use bevy_app::{AppExit, ScheduleRunnerPlugin, Update};
use bevy_ecs::prelude::*;
use oxeon::ModReport;
use oxeon_editor::printable;
use oxeon_editor_app::{Core, PluginRefused};

/// The lines read from standard input, by a thread of their own so the
/// app's frames go on while none comes.
#[derive(Resource)]
struct Lines(Mutex<Receiver<String>>);

const USAGE: &str = "usage: oxeon-editor [--headless] [--no-plugins] [--config <folder>] [--build-deadline <seconds>]";

fn main() {
    // Plugins are installed in `--config <folder>`, by default
    // `$OXEON_HOME/editor` (`~/.oxeon/editor`).
    let mut config: Option<std::path::PathBuf> = None;
    let mut build = oxeon_editor_app::PluginBuild::default();
    let mut headless = false;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--headless" {
            headless = true;
            continue;
        }
        if arg == "--no-plugins" {
            build.no_plugins = true;
            continue;
        }
        match (arg.as_str(), args.next()) {
            ("--config", Some(dir)) if config.is_none() => config = Some(dir.into()),
            ("--build-deadline", Some(seconds)) => match seconds
                .parse::<f64>()
                .ok()
                .filter(|s| *s > 0.0)
                .and_then(|s| Duration::try_from_secs_f64(s).ok())
            {
                Some(deadline) => build.deadline = deadline,
                None => {
                    eprintln!(
                        "error: `--build-deadline` takes a positive number of seconds, not `{seconds}`"
                    );
                    eprintln!("{USAGE}");
                    std::process::exit(2);
                }
            },
            _ => {
                eprintln!("{USAGE}");
                std::process::exit(2);
            }
        }
    }
    let config = config.or_else(|| {
        oxeon_package::git::oxeon_home()
            .ok()
            .map(|home| home.join("editor"))
    });
    if build.no_plugins {
        eprintln!(
            "note: the editor starts without plugins (`--no-plugins`): `:plugins` lists those installed, `:uninstall <name>` removes one"
        );
    }
    let editor = || match &config {
        Some(config) => oxeon_editor::Editor::with_config(config),
        None => oxeon_editor::Editor::new(),
    };
    if !headless && has_display() {
        // Bevy panics when the window or the renderer can't start (no
        // display, as over SSH; no GPU): then the editor runs headless.
        // A panic once the window opened is a panic.
        let window = std::panic::catch_unwind(AssertUnwindSafe(|| {
            oxeon_editor_app::window_app(editor())
                .insert_resource(build.clone())
                .add_systems(Update, (report, window_opened))
                .run();
        }));
        match window {
            Ok(()) => return,
            Err(panic) if WINDOW_OPENED.load(Ordering::Relaxed) => std::panic::resume_unwind(panic),
            Err(_) => eprintln!(
                "note: the window couldn't open, so the editor runs headless, its command line standard input (`--headless` skips the window)"
            ),
        }
    }
    let (send, lines) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            if send.send(line).is_err() {
                break;
            }
        }
    });
    oxeon_editor_app::app(editor())
        .add_plugins(ScheduleRunnerPlugin::run_loop(Duration::from_millis(16)))
        .insert_resource(Lines(Mutex::new(lines)))
        .insert_resource(build)
        .add_systems(Update, (report, command_line).chain())
        .run();
}

/// Set once Bevy has made the window (`WindowCreated`).
static WINDOW_OPENED: AtomicBool = AtomicBool::new(false);

fn window_opened(mut created: MessageReader<bevy::window::WindowCreated>) {
    if created.read().count() > 0 {
        WINDOW_OPENED.store(true, Ordering::Relaxed);
    }
}

/// Whether a window may open: on Windows and macOS, always (main falls
/// back to headless when it doesn't); elsewhere, when a Wayland or X11
/// display is named.
fn has_display() -> bool {
    cfg!(any(windows, target_os = "macos"))
        || ["WAYLAND_DISPLAY", "DISPLAY"]
            .iter()
            .any(|name| std::env::var_os(name).is_some_and(|v| !v.is_empty()))
}

/// Refused plugins, and what happens to those loaded: on standard error.
fn report(mut refused: MessageReader<PluginRefused>, mut reports: MessageReader<ModReport>) {
    for PluginRefused { plugin, error } in refused.read() {
        match plugin {
            Some(name) => eprintln!(
                "error[{}]: plugin `{name}` isn't loaded: {}",
                error.code,
                printable(&error.message)
            ),
            None => eprintln!("error[{}]: {}", error.code, printable(&error.message)),
        }
    }
    for report in reports.read() {
        match report {
            ModReport::Loaded { .. } => {}
            ModReport::CompileFailed { name, errors, .. } => {
                eprintln!("error: plugin `{name}` doesn't compile");
                // A diagnostic quotes the plugin's source: each line is
                // printed as it holds, its hidden characters escaped.
                for line in errors.iter().flat_map(|error| error.lines()) {
                    eprintln!("{}", printable(line));
                }
            }
            ModReport::Failed(failure) => eprintln!(
                "error: plugin `{}`: `{}` failed: {}",
                failure.name,
                failure.system,
                printable(&failure.error)
            ),
        }
    }
}

/// Runs the lines read since the last frame; stops the app once standard
/// input ended.
fn command_line(lines: Res<Lines>, mut core: ResMut<Core>, mut exit: MessageWriter<AppExit>) {
    let lines = lines.0.lock().unwrap_or_else(|e| e.into_inner());
    let stdout = std::io::stdout();
    loop {
        let line = match lines.try_recv() {
            Ok(line) => line,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                exit.write(AppExit::Success);
                return;
            }
        };
        match core.editor.run_line(&line) {
            Ok(serde_json::Value::Null) => {}
            Ok(value) => {
                let pretty = serde_json::to_string_pretty(&value).unwrap_or_default();
                let _ = writeln!(stdout.lock(), "{pretty}");
            }
            Err(error) => eprintln!("error[{}]: {}", error.code, printable(&error.message)),
        }
    }
}
