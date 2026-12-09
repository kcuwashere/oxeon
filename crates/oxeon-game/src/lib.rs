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
//! the runner watches it and reloads the game in its window. `oxeon build`
//! puts the game at the end of a copy of the runner, as it puts a program
//! on `oxeon-standalone`: the game's module, its native code and its
//! assets, which the runner finds in its own file and runs.
//!
//! Either way the game's module comes compiled ahead of time, to native
//! code: the runner has no compiler (Wasmtime's Cranelift, and Oxeon's),
//! which a game that loads mods of its own would need (the `compiler`
//! feature).
//!
//! With `OXEON_GAME_HEADLESS=<frames>`, it runs without a window or a
//! graphics card, for that many frames at 60 a second, each one 1/60 s of
//! the game's time, then stops: for tests, and CI.

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use bevy::app::ScheduleRunnerPlugin;
use bevy::asset::io::memory::{Dir, MemoryAssetReader};
use bevy::asset::io::{AssetSourceBuilder, AssetSourceId};
use bevy::log::LogPlugin;
use bevy::prelude::*;
use bevy::render::RenderPlugin;
use bevy::render::settings::WgpuSettings;
use bevy::time::TimeUpdateStrategy;
use bevy::window::ExitCondition;
use bevy::winit::WinitPlugin;
use oxeon::prelude::*;
pub use oxeon_standalone::game::{GameRun, RunKey};
use oxeon_standalone::oxeon_runtime::{OsGrants, RuntimeConfig};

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

/// The runner's `main`: runs the game at the end of its own file (a built
/// game's), or the one in the file its argument names (`oxeon run`'s).
///
/// It's called first, before any other thread starts: it takes the key
/// `oxeon run` gave it out of its environment.
pub fn main() -> ExitCode {
    let key = take_key();
    if let Some(code) = oxeon_standalone::inspect_self() {
        return code;
    }
    if let Some(payload) = oxeon_standalone::embedded() {
        return run(payload.and_then(|p| {
            let mode = Mode::from_env()?;
            Ok(app(Start::built(p)?, mode, None))
        }));
    }
    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    let [file] = args.as_slice() else {
        // What it is, for `oxeon build` (which reads this text from the
        // file) and for anyone who runs it by itself.
        eprint!("{}", oxeon_standalone::game::MARKER);
        eprintln!(
            "oxeon-game {}: runs games written in Oxeon. `oxeon run` in a game's package (one with `[game]` in its `Oxeon.toml`) runs the game on it, and `oxeon build` makes an executable of it.",
            env!("CARGO_PKG_VERSION")
        );
        return ExitCode::from(2);
    };
    let file = PathBuf::from(file);
    run((|| {
        let mode = Mode::from_env()?;
        let key = key.ok_or_else(|| {
            format!(
                "`{}` is a game `oxeon run` runs: run it with `oxeon run` in its package",
                file.display()
            )
        })?;
        let game = GameRun::read(&file, &key)?;
        Ok(app(game.into(), mode, Some((file, key))))
    })())
}

/// Runs `app`, or says why it can't.
fn run(app: Result<App, String>) -> ExitCode {
    match app {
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

/// The key `oxeon run` signed the game's file with
/// ([`oxeon_standalone::game::KEY_VAR`]), taken out of the environment:
/// the game, and what it runs, never see it.
fn take_key() -> Option<RunKey> {
    let var = oxeon_standalone::game::KEY_VAR;
    let text = std::env::var_os(var)?;
    // SAFETY: called first in `main`, before any other thread starts,
    // so nothing reads the environment meanwhile.
    unsafe { std::env::remove_var(var) };
    RunKey::from_hex(text.to_str()?)
}

/// A game to run: from `oxeon run`'s file, or from a built game's payload.
pub struct Start {
    pub name: String,
    pub title: String,
    pub width: u32,
    pub height: u32,
    pub assets: Assets,
    /// Its `[sandbox]`'s settings, for each call of its systems.
    pub config: RuntimeConfig,
    /// What it may reach of the operating system.
    pub os: OsGrants,
    /// Its module, with its metadata, and its native code, compiled from
    /// it ahead of time with `config`'s settings.
    pub module: Vec<u8>,
    pub code: Vec<u8>,
    /// The files bundled with it (`[package] include`), unpacked for the
    /// run, which `os` grants: kept while it runs.
    pub bundle: Option<oxeon_standalone::Extracted>,
}

/// Where a game's assets are loaded from (`AssetServer::load`).
pub enum Assets {
    /// A folder: the package's `assets`, for `oxeon run`.
    Folder(PathBuf),
    /// Files by their paths, in memory: a built game's.
    Files(oxeon_standalone::Bundle),
}

impl From<GameRun> for Start {
    fn from(run: GameRun) -> Start {
        Start {
            name: run.name,
            title: run.title,
            width: run.width,
            height: run.height,
            assets: Assets::Folder(run.assets),
            config: run.config,
            os: run.os,
            module: run.module,
            code: run.code,
            bundle: None,
        }
    }
}

impl Start {
    /// A built game: its payload, its arguments this command line's, its
    /// `[sandbox]`'s folders found from where it runs, as a built
    /// program's are.
    pub fn built(payload: oxeon_standalone::Payload) -> Result<Start, String> {
        let Some(game) = payload.game else {
            return Err(
                "this is a program, which runs on oxeon-standalone, not on oxeon-game: build it again with `oxeon build`"
                    .to_owned(),
            );
        };
        let platform = oxeon_standalone::platform();
        if payload.platform != platform {
            return Err(format!(
                "`{}` was built for {}, and this is {platform}",
                payload.name, payload.platform
            ));
        }
        let args: Vec<String> = std::env::args().skip(1).collect();
        let mut os = payload
            .grants
            .os_grants(&payload.name, &args, std::path::Path::new("."))?;
        let bundle = oxeon_standalone::Extracted::new(&payload.bundle)?;
        if let Some(b) = &bundle {
            b.grant(&mut os)?;
        }
        Ok(Start {
            name: payload.name,
            title: game.title,
            width: game.width,
            height: game.height,
            assets: Assets::Files(game.assets),
            config: payload.config,
            os,
            module: payload.wasm,
            code: payload.code,
            bundle,
        })
    }
}

/// The game, its grants, and the file it came from.
#[derive(Resource)]
struct Game {
    name: String,
    module: Vec<u8>,
    code: Arc<[u8]>,
    os: OsGrants,
    /// The file to watch for new versions, for `oxeon run`.
    file: Option<Watched>,
    /// Whether a version of it has loaded.
    loaded: bool,
    mode: Mode,
    _bundle: Option<oxeon_standalone::Extracted>,
}

/// `oxeon run`'s file: where it is, how it was when last read, and the key
/// its versions are signed with.
struct Watched {
    path: PathBuf,
    seen: Option<(u64, SystemTime)>,
    key: RunKey,
}

impl Game {
    /// The message that loads its module.
    fn load(&self) -> LoadGameModule {
        let load = LoadGameModule::new(self.name.clone(), self.module.clone(), self.os.clone());
        // SAFETY: the code is the built game's own (from its executable's
        // file), or from the file `oxeon run` wrote and signed with the key
        // it gave this runner, which was checked when it was read. Either
        // way it was compiled from `module`.
        unsafe { load.with_code(self.code.clone()) }
    }
}

/// The file's size and when it changed.
fn stamp(file: &std::path::Path) -> Option<(u64, SystemTime)> {
    let meta = std::fs::metadata(file).ok()?;
    Some((meta.len(), meta.modified().ok()?))
}

/// The Bevy app that runs `run`, as `mode` says, watching `file` (the
/// game's, signed with the key) for new versions.
pub fn app(run: Start, mode: Mode, file: Option<(PathBuf, RunKey)>) -> App {
    let mut app = App::new();
    let file_path = match run.assets {
        Assets::Folder(folder) => folder.to_string_lossy().into_owned(),
        Assets::Files(files) => {
            // Bevy's own in-memory source, as its embedded assets use, in
            // place of the folder: registered before `AssetPlugin`.
            let dir = Dir::default();
            for (path, bytes) in files {
                dir.insert_asset(std::path::Path::new(&path), bytes);
            }
            app.register_asset_source(
                AssetSourceId::Default,
                AssetSourceBuilder::new(move || Box::new(MemoryAssetReader { root: dir.clone() })),
            );
            AssetPlugin::default().file_path
        }
    };
    let plugins = DefaultPlugins.set(AssetPlugin {
        file_path,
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
        code: run.code.into(),
        os: run.os,
        file: file.map(|(path, key)| Watched {
            seen: stamp(&path),
            path,
            key,
        }),
        loaded: false,
        mode,
        _bundle: run.bundle,
    })
    .add_systems(Startup, load_game)
    .add_systems(PreUpdate, report_game)
    .add_systems(Update, watch_game);
    app
}

/// Loads the game's module.
fn load_game(game: Res<Game>, mut loads: MessageWriter<LoadGameModule>) {
    loads.write(game.load());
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
    let Some(file) = &mut game.file else {
        return;
    };
    let now = stamp(&file.path);
    if now == file.seen {
        return;
    }
    file.seen = now;
    let read = GameRun::read(&file.path, &file.key);
    // (Its grants stay those it started with.)
    let run = match read {
        Ok(run) => run,
        Err(message) => {
            error!("{message}");
            return;
        }
    };
    if run.module != game.module {
        game.module = run.module;
        game.code = run.code.into();
        loads.write(game.load());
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
