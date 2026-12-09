//! Games written in Oxeon, run headless (`OXEON_GAME_HEADLESS`): no window
//! or graphics card, as on CI.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use oxeon_game::{GameRun, Mode};
use oxeon_standalone::oxeon_runtime::{DirGrant, OsGrants, RuntimeConfig};

/// `source`, a game's root module, compiled as `oxeon` compiles it, with
/// its metadata.
fn module(source: &str) -> Vec<u8> {
    let source = source.to_owned();
    // The compiler's passes recurse: on a stack as big as `oxeon`'s.
    std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(move || {
            let prelude = oxeon_compiler::game_prelude();
            let options = oxeon_compiler::Options {
                target: oxeon_compiler::Target::Game,
                file: Some("src/main.ox".to_owned()),
                ..Default::default()
            };
            let compiled = oxeon_compiler::compile_with_options(&source, &prelude, &options)
                .unwrap_or_else(|e| panic!("the game doesn't compile: {e:?}"));
            oxeon_compiler::metadata::embed(&compiled, &prelude)
        })
        .unwrap()
        .join()
        .unwrap()
}

/// A folder of its own for a test, empty.
fn folder(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("assets")).unwrap();
    std::fs::create_dir_all(dir.join("data")).unwrap();
    dir
}

/// The game `source` in `dir`, which may write its `data` folder.
fn game(dir: &Path, source: &str) -> GameRun {
    GameRun {
        built_by: env!("CARGO_PKG_VERSION").to_owned(),
        name: "fall".to_owned(),
        title: "Fall".to_owned(),
        width: 320,
        height: 240,
        assets: dir.join("assets"),
        config: RuntimeConfig::default(),
        os: OsGrants {
            args: vec!["fall".to_owned()],
            dirs: vec![DirGrant {
                host: dir.join("data"),
                guest: "data".to_owned(),
                write: true,
            }],
            ..OsGrants::default()
        },
        module: module(source),
    }
}

/// A square that falls: a camera and a sprite from `Startup`, a resource of
/// its own, `Time`, a query with a filter, and its frame count written to a
/// file every ten frames.
const FALL: &str = r#"
#[derive(Component)]
struct Square;

#[derive(Resource, Default)]
struct Frames(u32);

pub fn plugin(app: &mut App) {
    app.init_resource::<Frames>();
    app.add_systems(Startup, setup);
    app.add_systems(Update, (fall, count).chain());
}

fn setup(mut commands: Commands) {
    commands.spawn(Camera2d);
    commands.spawn((
        Square,
        Sprite::from_color(Color::srgb(0.2, 0.6, 1.0), Vec2::new(40.0, 40.0)),
        Transform::from_xyz(0.0, 100.0, 0.0),
    ));
    println!("VERSION");
}

fn fall(time: Res<Time>, mut squares: Query<&mut Transform, With<Square>>) {
    for mut t in &mut squares {
        t.translation.y -= 60.0 * time.delta_secs();
    }
}

fn count(mut frames: ResMut<Frames>, squares: Query<&Transform, With<Square>>) {
    frames.0 += 1;
    if frames.0 % 10 == 0 {
        for t in &squares {
            println!("frame {}: y = {:.1}", frames.0, t.translation.y);
        }
        std::fs::write("data/frames.txt", format!("{}", frames.0)).unwrap();
    }
}
"#;

/// The runner, on the game file `file`, headless for `frames` frames.
fn runner(file: &Path, frames: u64) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_oxeon-game"));
    command
        .arg(file)
        .env("OXEON_GAME_HEADLESS", frames.to_string())
        .env("NO_COLOR", "1");
    command
}

/// What Bevy's renderer would have drawn is the same as a window's: the
/// built-ins the runner registers are those `oxeon` compiles games with,
/// so a game's module loads (its metadata names the bindings it was
/// compiled against).
#[test]
fn the_runner_has_the_builtins_games_are_compiled_with() {
    let dir = folder("builtins");
    let mut app = oxeon_game::app(game(&dir, FALL), Mode::Headless { frames: 1 }, None);
    app.finish();
    app.cleanup();
    let code = |text: &str| -> Vec<String> {
        text.lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !(l.starts_with("//") && !l.starts_with("///")))
            .map(str::to_owned)
            .collect()
    };
    let bindings = app.world().resource::<oxeon::OxeonBindings>();
    assert_eq!(
        code(&bindings.prelude),
        code(&oxeon_compiler::game_prelude())
    );
}

/// A game runs: its systems move its sprite each frame by its time, its
/// `println!`s print, and it writes the folder it's granted.
#[test]
fn a_game_runs_headless() {
    let dir = folder("runs");
    let file = dir.join("fall.run");
    game(&dir, FALL).write(&file).unwrap();
    let out = runner(&file, 30).output().unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stdout}\n{stderr}");
    assert_eq!(
        stdout, "VERSION\nframe 10: y = 90.0\nframe 20: y = 80.0\nframe 30: y = 70.0\n",
        "{stderr}"
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("data").join("frames.txt")).unwrap(),
        "30"
    );
}

/// What its `[sandbox]` doesn't grant, it doesn't reach: without the
/// folder, writing to it fails, and the game's `unwrap` panics, which ends
/// it with Rust's exit code for a panic.
#[test]
fn a_game_reaches_only_what_it_is_granted() {
    let dir = folder("granted");
    let file = dir.join("fall.run");
    let mut run = game(&dir, FALL);
    run.os.dirs.clear();
    run.write(&file).unwrap();
    let out = runner(&file, 30).output().unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(101), "{stderr}");
    assert!(stderr.contains("panicked at src/main.ox:"), "{stderr}");
    assert!(!dir.join("data").join("frames.txt").exists());
}

/// When the file changes (`oxeon run` writes it again when the source
/// changes), the game starts again with the new version, in the same run.
#[test]
fn a_new_version_reloads_the_game() {
    let dir = folder("reload");
    let file = dir.join("fall.run");
    let mut run = game(&dir, &FALL.replace("VERSION", "first"));
    run.write(&file).unwrap();
    let mut child = runner(&file, 600)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut next = || lines.next().expect("a line").unwrap();
    assert_eq!(next(), "first");
    assert_eq!(next(), "frame 10: y = 90.0");
    run.module = module(
        &FALL
            .replace("VERSION", "second")
            .replace("60.0 *", "120.0 *"),
    );
    run.write(&file).unwrap();
    let start = Instant::now();
    while next() != "second" {
        assert!(start.elapsed() < Duration::from_secs(20), "no reload");
    }
    // From the start again: its resource and its square are new.
    assert_eq!(next(), "frame 10: y = 80.0");
    child.kill().unwrap();
    let _ = child.wait();
}

/// A game that doesn't load stops the runner, saying why.
#[test]
fn a_game_that_does_not_load_stops() {
    let dir = folder("broken");
    let file = dir.join("fall.run");
    let mut run = game(&dir, FALL);
    // Compiled against other bindings: the metadata says so.
    run.module = {
        let prelude = format!("{}\npub struct Extra;\n", oxeon_compiler::game_prelude());
        std::thread::Builder::new()
            .stack_size(64 << 20)
            .spawn(move || {
                let options = oxeon_compiler::Options {
                    target: oxeon_compiler::Target::Game,
                    ..Default::default()
                };
                let c = oxeon_compiler::compile_with_options(FALL, &prelude, &options).unwrap();
                oxeon_compiler::metadata::embed(&c, &prelude)
            })
            .unwrap()
            .join()
            .unwrap()
    };
    run.write(&file).unwrap();
    let out = runner(&file, 30).output().unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{stderr}");
    assert!(
        stderr.contains("the module was compiled against other game bindings"),
        "{stderr}"
    );
}

/// The runner says what it is when it's given no game, and refuses a file
/// of another version of oxeon.
#[test]
fn what_the_runner_refuses() {
    let out = Command::new(env!("CARGO_BIN_EXE_oxeon-game"))
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("runs games written in Oxeon"));
    let dir = folder("version");
    let file = dir.join("fall.run");
    let mut run = game(&dir, FALL);
    run.built_by = "0.0.1".to_owned();
    run.write(&file).unwrap();
    let out = runner(&file, 1).output().unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{stderr}");
    assert!(
        stderr.contains("the game was compiled by oxeon 0.0.1, and this runner is oxeon-game"),
        "{stderr}"
    );
}

/// A call that runs out of its `[sandbox]`'s fuel stops the game's
/// systems, as a mod's; headless, that ends the run.
#[test]
fn a_game_out_of_fuel_stops_headless() {
    let dir = folder("fuel");
    let file = dir.join("spin.run");
    let spin = "pub fn plugin(app: &mut App) {\n    app.add_systems(Update, spin);\n}\n\nfn spin() {\n    let mut n: u64 = 0;\n    while n < u64::MAX {\n        n += 1;\n    }\n}\n";
    game(&dir, spin).write(&file).unwrap();
    let out = runner(&file, 30).output().unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{stderr}");
    assert!(stderr.contains("fuel"), "{stderr}");
}
