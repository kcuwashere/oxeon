//! `oxeon-game`: the runner games written in Oxeon run on (docs/PROGRAMS.md,
//! section 8). It's Bevy's 2D engine (a window, the renderer, sprites, text
//! and input) with the mods' plugin, `OxeonPlugin`, which runs the game's
//! module as it runs a mod: its systems on Bevy's schedules, its values
//! crossing as a mod's do, Bevy's built-ins exposed
//! (`expose_bevy_to_mods`). Unlike a mod, the game's module reaches the
//! operating system as its `[sandbox]` grants, as a program does.
//!
//! `oxeon run` compiles the game and hands it over in a file
//! ([`GameRun`]), which it writes again when the game's source changes:
//! the runner watches it and reloads the game in its window.
//!
//! With `OXEON_GAME_HEADLESS=<frames>`, it runs without a window or a
//! graphics card, for that many frames at 60 a second, each one 1/60 s of
//! the game's time, then stops: for tests, and CI.

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{Duration, SystemTime};

use bevy::app::ScheduleRunnerPlugin;
use bevy::log::LogPlugin;
use bevy::prelude::*;
use bevy::render::RenderPlugin;
use bevy::render::settings::WgpuSettings;
use bevy::time::TimeUpdateStrategy;
use bevy::window::ExitCondition;
use bevy::winit::WinitPlugin;
use oxeon::prelude::*;
pub use oxeon_standalone::game::GameRun;

/// A frame's time when headless: Bevy's usual rate.
const FRAME: Duration = Duration::from_nanos(1_000_000_000 / 60);

/// How often the game's file is looked at for a new version.
const WATCH: Duration = Duration::from_millis(250);

/// How the game runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// In a window, until it's closed.
    Window,
    /// Without a window, for this many frames.
    Headless { frames: u64 },
}

impl Mode {
    /// `OXEON_GAME_HEADLESS`'s, or a window.
    pub fn from_env() -> Result<Mode, String> {
        match std::env::var("OXEON_GAME_HEADLESS") {
            Err(_) => Ok(Mode::Window),
            Ok(v) => v
                .trim()
                .parse()
                .map(|frames| Mode::Headless { frames })
                .map_err(|_| {
                    format!("`OXEON_GAME_HEADLESS` is a number of frames to run, not `{v}`")
                }),
        }
    }
}

/// The runner's `main`: runs the game in the file its argument names.
pub fn main() -> ExitCode {
    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    let [file] = args.as_slice() else {
        eprintln!(
            "oxeon-game {}: runs games written in Oxeon. `oxeon run` in a game's package (one with `[game]` in its `Oxeon.toml`) runs the game on it.",
            env!("CARGO_PKG_VERSION")
        );
        return ExitCode::from(2);
    };
    let file = PathBuf::from(file);
    let started = (|| {
        let mode = Mode::from_env()?;
        let run = GameRun::read(&file)?;
        Ok::<_, String>(app(run, mode, Some(file)))
    })();
    match started {
        Ok(mut app) => match app.run() {
            AppExit::Success => ExitCode::SUCCESS,
            AppExit::Error(code) => ExitCode::from(code.get()),
        },
        Err(message) => {
            eprintln!("error: {message}");
            ExitCode::FAILURE
        }
    }
}

/// The game, its grants, and the file it came from.
#[derive(Resource)]
struct Game {
    name: String,
    module: Vec<u8>,
    os: oxeon_standalone::oxeon_runtime::OsGrants,
    /// The file to watch for new versions, and how it was when last read.
    file: Option<(PathBuf, Option<(u64, SystemTime)>)>,
    /// Whether a version of it has loaded.
    loaded: bool,
    mode: Mode,
}

/// The file's size and when it changed.
fn stamp(file: &std::path::Path) -> Option<(u64, SystemTime)> {
    let meta = std::fs::metadata(file).ok()?;
    Some((meta.len(), meta.modified().ok()?))
}

/// The Bevy app that runs `run`, as `mode` says, watching `file` (the
/// game's) for new versions.
pub fn app(run: GameRun, mode: Mode, file: Option<PathBuf>) -> App {
    let mut app = App::new();
    let plugins = DefaultPlugins.set(AssetPlugin {
        file_path: run.assets.to_string_lossy().into_owned(),
        ..default()
    });
    match mode {
        Mode::Window => {
            app.add_plugins(plugins.set(WindowPlugin {
                primary_window: Some(Window {
                    title: run.title.clone(),
                    resolution: (run.width, run.height).into(),
                    ..default()
                }),
                ..default()
            }));
        }
        Mode::Headless { frames } => {
            app.add_plugins(
                plugins
                    .set(WindowPlugin {
                        primary_window: None,
                        exit_condition: ExitCondition::DontExit,
                        ..default()
                    })
                    .disable::<WinitPlugin>()
                    // No graphics card: Bevy's renderer is there, and does
                    // nothing (and says so, which isn't news here).
                    .set(RenderPlugin {
                        render_creation: WgpuSettings {
                            backends: None,
                            ..default()
                        }
                        .into(),
                        ..default()
                    })
                    .set(LogPlugin {
                        filter: format!(
                            "{},bevy_extract=off,bevy_render=off,bevy_gizmos_render=off",
                            bevy::log::DEFAULT_FILTER
                        ),
                        ..default()
                    })
                    .add(ScheduleRunnerPlugin::run_loop(FRAME)),
            )
            .insert_resource(TimeUpdateStrategy::ManualDuration(FRAME))
            // Its frames are counted from the game's first, when it has
            // loaded.
            .add_systems(
                Last,
                move |game: Res<Game>, mut n: Local<u64>, mut exit: MessageWriter<AppExit>| {
                    if game.loaded {
                        *n += 1;
                        if *n >= frames {
                            exit.write(AppExit::Success);
                        }
                    }
                },
            );
        }
    }
    app.add_plugins(OxeonPlugin {
        runtime: run.config.clone(),
        // A new version starts the game again, in the same window: its
        // `Startup` systems run again, on what it spawned despawned.
        restart_on_reload: true,
        // Its `[sandbox]`'s fuel is each call's; a frame has no budget of
        // its own, as a Rust game's frame hasn't.
        fuel_per_frame: None,
        ..default()
    })
    .expose_bevy_to_mods()
    .insert_resource(Game {
        name: run.name,
        module: run.module,
        os: run.os,
        file: file.map(|f| {
            let seen = stamp(&f);
            (f, seen)
        }),
        loaded: false,
        mode,
    })
    .add_systems(Startup, load_game)
    .add_systems(PreUpdate, report_game)
    .add_systems(Update, watch_game);
    app
}

/// Loads the game's module.
fn load_game(game: Res<Game>, mut loads: MessageWriter<LoadGameModule>) {
    loads.write(LoadGameModule {
        name: game.name.clone(),
        module: game.module.clone(),
        os: game.os.clone(),
    });
}

/// Loads a new version of the game when its file changes.
fn watch_game(
    mut game: ResMut<Game>,
    time: Res<Time<Real>>,
    mut since: Local<Duration>,
    mut loads: MessageWriter<LoadGameModule>,
) {
    *since += time.delta();
    if *since < WATCH {
        return;
    }
    *since = Duration::ZERO;
    let Some((file, seen)) = &game.file else {
        return;
    };
    let now = stamp(file);
    if now == *seen {
        return;
    }
    let file = file.clone();
    // (Its grants stay those it started with.)
    let module = match GameRun::read(&file) {
        Ok(run) => run.module,
        Err(message) => {
            error!("{message}");
            return;
        }
    };
    game.file = Some((file, now));
    if module != game.module {
        game.module = module;
        loads.write(LoadGameModule {
            name: game.name.clone(),
            module: game.module.clone(),
            os: game.os.clone(),
        });
    }
}

/// Stops when the game doesn't load at first, and, headless, when it
/// fails: there's nothing to run, or nothing more.
fn report_game(
    mut game: ResMut<Game>,
    mut reports: MessageReader<ModReport>,
    mut exit: MessageWriter<AppExit>,
) {
    for report in reports.read() {
        match report {
            ModReport::Loaded { name, .. } if *name == game.name => game.loaded = true,
            ModReport::CompileFailed { name, .. } if *name == game.name && !game.loaded => {
                exit.write(AppExit::error());
            }
            ModReport::Failed(failure)
                if failure.name == game.name && matches!(game.mode, Mode::Headless { .. }) =>
            {
                exit.write(AppExit::error());
            }
            _ => {}
        }
    }
}
