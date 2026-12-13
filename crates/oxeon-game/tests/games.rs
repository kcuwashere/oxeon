//! Games written in Oxeon, run headless (`OXEON_GAME_HEADLESS`): no window
//! or graphics card, as on CI.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use oxeon_game::harness::{Harness, Keys};
use oxeon_game::{GameRun, Mode, RunKey};
use oxeon_runtime::{DirGrant, OsGrants, Runtime, RuntimeConfig};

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

/// `module`'s native code, as `oxeon` compiles it ahead of time for the
/// runner, which has no compiler.
fn code(module: &[u8]) -> Vec<u8> {
    Runtime::new(RuntimeConfig::default())
        .unwrap()
        .precompile(module)
        .unwrap()
}

/// The key the tests sign games' files with, as `oxeon run` does.
fn key() -> RunKey {
    RunKey::from_hex(&"5a".repeat(32)).unwrap()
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
        shared: Vec::new(),
        code: code(&module(source)),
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
        .env("OXEON_GAME_KEY", key().to_hex())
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
    let harness = Harness {
        mode: Mode::Headless { frames: 1 },
        keys: Keys::default(),
        snapshots: None,
        started: false,
    };
    let mut app = oxeon_game::app(game(&dir, FALL).into(), harness, None);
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

/// The runner has Bevy UI's widgets and picking on UI nodes: a game's
/// `Button` triggers `Activate` when it's clicked, as in a Rust game with
/// Bevy's `ui` feature.
#[test]
fn the_runner_has_bevys_buttons() {
    let dir = folder("buttons");
    let harness = Harness {
        mode: Mode::Headless { frames: 1 },
        keys: Keys::default(),
        snapshots: None,
        started: false,
    };
    let app = oxeon_game::app(game(&dir, FALL).into(), harness, None);
    assert!(app.is_plugin_added::<bevy::ui_widgets::ButtonPlugin>());
    assert!(app.is_plugin_added::<bevy::ui::picking_backend::UiPickingPlugin>());
}

/// A game runs: its systems move its sprite each frame by its time, its
/// `println!`s print, and it writes the folder it's granted.
#[test]
fn a_game_runs_headless() {
    let dir = folder("runs");
    let file = dir.join("fall.run");
    game(&dir, FALL).write(&file, &key()).unwrap();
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
    run.write(&file, &key()).unwrap();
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
    run.write(&file, &key()).unwrap();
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
    run.code = code(&run.module);
    run.write(&file, &key()).unwrap();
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
    run.code = code(&run.module);
    run.write(&file, &key()).unwrap();
    let out = runner(&file, 30).output().unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{stderr}");
    assert!(
        stderr.contains("the module was compiled against other game bindings"),
        "{stderr}"
    );
}

/// FALL, its `Frames` from a dependency (`common`), as `oxeon` compiles a
/// game depending on a package: the dependency's types are shared under
/// `shared`.
fn with_dependency(dir: &Path, shared: &str) -> Vec<u8> {
    use oxeon_compiler::sources::{Crate, Disk, load};
    let write = |path: PathBuf, text: &str| {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    let root = dir.join("fall/src/main.ox");
    let common = dir.join("common/src/lib.ox");
    write(
        root.clone(),
        &FALL
            .replace(
                "#[derive(Resource, Default)]\nstruct Frames(u32);",
                "use common::Frames;",
            )
            .replace("VERSION", "shared"),
    );
    write(
        common.clone(),
        "#[derive(Resource, Default)]\npub struct Frames(pub u32);\n",
    );
    let mut crates = vec![Crate::new("fall", root), Crate::new("common", common)];
    crates[0].deps = vec![("common".to_owned(), 1)];
    crates[1].shared = Some(shared.to_owned());
    let program = load(&crates, &Disk);
    let shared = shared.to_owned();
    std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(move || {
            let prelude = oxeon_compiler::game_prelude();
            let options = oxeon_compiler::Options {
                target: oxeon_compiler::Target::Game,
                ..Default::default()
            };
            let c = oxeon_compiler::compile_program_with(&program, &prelude, &options)
                .unwrap_or_else(|e| panic!("the game doesn't compile: {e:?}"));
            assert_eq!(c.shared_crates, [shared]);
            oxeon_compiler::metadata::embed(&c, &prelude)
        })
        .unwrap()
        .join()
        .unwrap()
}

/// A game's module uses its dependencies' shared types under the names
/// `oxeon` hands over with it (in the signed file), never under those the
/// module lists itself: without them, it's refused.
#[test]
fn a_game_shares_only_the_names_oxeon_hands_over() {
    let dir = folder("shared");
    let file = dir.join("fall.run");
    let shared = "common@0.1#3fa0c1d2e4b5a697";
    let mut run = game(&dir, FALL);
    run.module = with_dependency(&dir, shared);
    run.code = code(&run.module);
    run.shared = vec![shared.to_owned()];
    run.write(&file, &key()).unwrap();
    let out = runner(&file, 10).output().unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stdout}\n{stderr}");
    assert_eq!(stdout, "shared\nframe 10: y = 90.0\n", "{stderr}");
    run.shared.clear();
    run.write(&file, &key()).unwrap();
    let out = runner(&file, 10).output().unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{stderr}");
    assert!(
        stderr.contains(&format!("it uses the types shared by the mods depending on `{shared}`, which whoever loaded the game's module didn't hand over with it")),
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
    run.write(&file, &key()).unwrap();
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
    game(&dir, spin).write(&file, &key()).unwrap();
    let out = runner(&file, 30).output().unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{stderr}");
    assert!(stderr.contains("fuel"), "{stderr}");
}

/// A 2x2 picture, as a PNG.
const SQUARE_PNG: &[u8] = &[
    137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 2, 0, 0, 0, 2, 8, 6, 0,
    0, 0, 114, 182, 13, 36, 0, 0, 0, 17, 73, 68, 65, 84, 120, 156, 99, 48, 158, 249, 255, 63, 8,
    51, 192, 24, 0, 94, 230, 11, 41, 22, 232, 89, 138, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96,
    130,
];

/// [`FALL`], with a picture from its assets and one that isn't there.
fn pictures() -> String {
    FALL.replace(
        "fn setup(mut commands: Commands) {",
        "fn setup(mut commands: Commands, assets: Res<AssetServer>) {\n    commands.spawn(Sprite::from_image(assets.load(\"pictures/square.png\")));\n    commands.spawn(Sprite::from_image(assets.load(\"missing.png\")));",
    )
}

/// `source` built as `oxeon build` builds a game, into `dir`: the runner,
/// then the game, its native code and its assets.
fn built(dir: &Path, source: &str, assets: oxeon_standalone::Bundle) -> PathBuf {
    let module = module(source);
    let payload = oxeon_standalone::Payload {
        built_by: env!("CARGO_PKG_VERSION").to_owned(),
        platform: oxeon_standalone::platform(),
        name: "fall".to_owned(),
        code: code(&module),
        wasm: module,
        config: RuntimeConfig::default(),
        log_sites: Vec::new(),
        grants: oxeon_standalone::ProgramGrants {
            fs_write: vec!["data".to_owned()],
            ..Default::default()
        },
        frames: None,
        bundle: vec![("words/hello.txt".to_owned(), b"hello".to_vec())],
        extensions: Vec::new(),
        tests: None,
        game: Some(oxeon_standalone::GameInfo {
            title: "Fall".to_owned(),
            width: 320,
            height: 240,
            assets,
            shared: Vec::new(),
        }),
    };
    let out = dir.join(format!("fall{}", std::env::consts::EXE_SUFFIX));
    oxeon_standalone::write(&out, Path::new(env!("CARGO_BIN_EXE_oxeon-game")), &payload).unwrap();
    out
}

/// A built game runs from its own file: its module's native code, its
/// assets from the file (not a folder), its bundled files, and the folders
/// its `[sandbox]` grants found from where it runs.
#[test]
fn a_built_game_runs_with_its_assets() {
    let dir = folder("built");
    let source = pictures().replace(
        "println!(\"VERSION\");",
        "println!(\"{}\", std::fs::read_to_string(\"words/hello.txt\").unwrap());",
    );
    let exe = built(
        &dir,
        &source,
        vec![("pictures/square.png".to_owned(), SQUARE_PNG.to_vec())],
    );
    // Nothing of it is in a folder: not its assets, not its module.
    std::fs::remove_dir_all(dir.join("assets")).unwrap();
    let out = Command::new(&exe)
        .current_dir(&dir)
        .env("OXEON_GAME_HEADLESS", "30")
        .env("NO_COLOR", "1")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stdout}\n{stderr}");
    assert_eq!(
        stdout, "hello\nframe 10: y = 90.0\nframe 20: y = 80.0\nframe 30: y = 70.0\n",
        "{stderr}"
    );
    // The picture it has loads; the one it hasn't is reported, as Bevy
    // reports it.
    assert!(stderr.contains("Path not found: missing.png"), "{stderr}");
    assert!(!stderr.contains("square.png"), "{stderr}");
    assert_eq!(
        std::fs::read_to_string(dir.join("data").join("frames.txt")).unwrap(),
        "30"
    );
    // `oxeon inspect`'s view of it.
    let out = Command::new(&exe)
        .env("OXEON_INSPECT", "1")
        .output()
        .unwrap();
    let shown = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{shown}");
    assert!(
        shown.starts_with("game:     fall (`Fall`, 320x240)\n"),
        "{shown}"
    );
    assert!(
        shown.contains(&format!(
            "runner:   oxeon-game {}, for {}\n",
            env!("CARGO_PKG_VERSION"),
            oxeon_standalone::platform()
        )),
        "{shown}"
    );
    assert!(shown.contains("assets:   1 file (74 bytes)\n"), "{shown}");
}

/// The runner runs `oxeon run`'s file only when it's signed with the key
/// `oxeon run` gave it: a game granted the file's folder can't write
/// native code of its own for the runner to load.
#[test]
fn the_runner_reads_only_files_signed_for_it() {
    let dir = folder("signed");
    let file = dir.join("fall.run");
    game(&dir, FALL).write(&file, &key()).unwrap();
    let out = runner(&file, 1)
        .env_remove("OXEON_GAME_KEY")
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{stderr}");
    assert!(
        stderr.contains("is a game `oxeon run` runs: run it with `oxeon run` in its package"),
        "{stderr}"
    );
    let out = runner(&file, 1)
        .env("OXEON_GAME_KEY", RunKey::random().unwrap().to_hex())
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{stderr}");
    assert!(
        stderr.contains("the game's file isn't the one `oxeon run` wrote for this run"),
        "{stderr}"
    );
}

/// The game sees neither the key nor its variable.
#[test]
fn the_game_does_not_see_the_key() {
    let dir = folder("key");
    let file = dir.join("fall.run");
    let mut run = game(
        &dir,
        &FALL.replace(
            "println!(\"VERSION\");",
            "println!(\"{:?}\", std::env::var(\"OXEON_GAME_KEY\"));",
        ),
    );
    run.os.env = vec![("OXEON_GAME_KEY".to_owned(), key().to_hex())];
    run.write(&file, &key()).unwrap();
    let out = runner(&file, 1).output().unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stdout}\n{stderr}");
    assert_eq!(stdout, "Err(NotPresent)\n", "{stderr}");
}
