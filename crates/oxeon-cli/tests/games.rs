//! `oxeon run` for games (packages with `[game]`): compiled by `oxeon`,
//! run by `oxeon-game`, and compiled again and reloaded when their source
//! changes; and `oxeon build`, which makes an executable of a game on
//! `oxeon-game`. The tests that run a game need the runner, which is built
//! apart (`crates/oxeon-game`, outside the workspace): they run when
//! `OXEON_GAME_RUNNER` names it, as CI's `game` job does, headless.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// A fresh, empty folder, removed when the test is done.
fn fresh(name: &str) -> Fresh {
    let dir = std::env::temp_dir().join(format!("oxeon-games-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    Fresh(dir)
}

struct Fresh(PathBuf);

impl std::ops::Deref for Fresh {
    type Target = PathBuf;
    fn deref(&self) -> &PathBuf {
        &self.0
    }
}

impl Drop for Fresh {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// `oxeon` in `dir`, its runner `runner`, headless for `frames` frames.
fn oxeon(dir: &Path, runner: &str, frames: u64) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_oxeon"));
    command
        .current_dir(dir)
        .env("NO_COLOR", "1")
        .env("OXEON_GAME_RUNNER", runner)
        .env("OXEON_GAME_HEADLESS", frames.to_string());
    command
}

/// The runner to run games on, if there's one.
fn runner() -> Option<String> {
    let runner = std::env::var("OXEON_GAME_RUNNER")
        .ok()
        .filter(|r| !r.is_empty());
    if runner.is_none() {
        eprintln!("skipped: OXEON_GAME_RUNNER doesn't name an oxeon-game to run games on");
    }
    runner
}

/// A game of two modules: a square falling, its height printed every ten
/// frames and its frame count kept in `data/frames.txt`.
fn game(dir: &Path) {
    write(
        &dir.join("Oxeon.toml"),
        "[package]\nname = \"fall\"\n\n[game]\ntitle = \"Fall\"\nwidth = 320\nheight = 240\n\n[sandbox]\nfs = { write = [\"data\"] }\n",
    );
    write(
        &dir.join("src").join("main.ox"),
        r#"mod speed;

#[derive(Component)]
struct Square;

#[derive(Resource, Default)]
struct Frames(u32);

pub fn plugin(app: &mut App) {
    app.init_resource::<Frames>()
        .add_systems(Startup, setup)
        .add_systems(Update, (fall, count).chain());
}

fn setup(mut commands: Commands) {
    commands.spawn(Camera2d);
    commands.spawn((
        Square,
        Sprite::from_color(Color::srgb(0.2, 0.6, 1.0), Vec2::new(40.0, 40.0)),
        Transform::from_xyz(0.0, 100.0, 0.0),
    ));
    println!("speed {}", speed::SPEED);
}

fn fall(time: Res<Time>, mut squares: Query<&mut Transform, With<Square>>) {
    for mut t in &mut squares {
        t.translation.y -= speed::SPEED * time.delta_secs();
    }
}

fn count(mut frames: ResMut<Frames>, squares: Query<&Transform, With<Square>>) {
    frames.0 += 1;
    if frames.0 % 10 == 0 {
        for t in &squares {
            println!("frame {}: y = {:.1}", frames.0, t.translation.y);
        }
        std::fs::write("data/frames.txt", frames.0.to_string()).unwrap();
    }
}
"#,
    );
    write(
        &dir.join("src").join("speed.ox"),
        "pub const SPEED: f32 = 60.0;\n",
    );
    std::fs::create_dir_all(dir.join("data")).unwrap();
}

/// `oxeon run` runs a game on `oxeon-game`: its systems, its output, the
/// folder it's granted, and the runner's exit status.
#[test]
fn oxeon_run_runs_a_game() {
    let Some(runner) = runner() else { return };
    let d = fresh("run");
    game(&d);
    let out = oxeon(&d, &runner, 30).arg("run").output().unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stdout}\n{stderr}");
    assert_eq!(
        stdout, "speed 60\nframe 10: y = 90.0\nframe 20: y = 80.0\nframe 30: y = 70.0\n",
        "{stderr}"
    );
    assert!(stderr.contains("Running `fall`"), "{stderr}");
    assert_eq!(
        std::fs::read_to_string(d.join("data").join("frames.txt")).unwrap(),
        "30"
    );
    // A panic ends it as Rust's does: 101.
    let main = std::fs::read_to_string(d.join("src").join("main.ox")).unwrap();
    write(
        &d.join("src").join("main.ox"),
        &main.replace(
            "frames.0 += 1;",
            "frames.0 += 1;\n    assert!(frames.0 < 5, \"too many frames\");",
        ),
    );
    let out = oxeon(&d, &runner, 30).arg("run").output().unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(101), "{stderr}");
    assert!(stderr.contains("too many frames"), "{stderr}");
}

/// A game depending on a package uses its types, which are shared with the
/// mods depending on it: `oxeon run` and the executable `oxeon build` makes
/// hand the runner the names they're shared under (the runner takes none
/// from the module itself).
#[test]
fn a_game_uses_a_dependencys_shared_types() {
    let Some(runner) = runner() else { return };
    let d = fresh("shared");
    let game_dir = d.join("fall");
    game(&game_dir);
    write(
        &d.join("common").join("Oxeon.toml"),
        "[package]\nname = \"common\"\nversion = \"0.1.0\"\n",
    );
    write(
        &d.join("common").join("src").join("lib.ox"),
        "#[derive(Resource, Default)]\npub struct Frames(pub u32);\n",
    );
    let manifest = std::fs::read_to_string(game_dir.join("Oxeon.toml")).unwrap();
    write(
        &game_dir.join("Oxeon.toml"),
        &format!("{manifest}\n[dependencies]\ncommon = {{ path = \"../common\" }}\n"),
    );
    let main = std::fs::read_to_string(game_dir.join("src").join("main.ox")).unwrap();
    write(
        &game_dir.join("src").join("main.ox"),
        &main.replace(
            "#[derive(Resource, Default)]\nstruct Frames(u32);",
            "use common::Frames;",
        ),
    );
    let expected = "speed 60\nframe 10: y = 90.0\n";
    let out = oxeon(&game_dir, &runner, 10).arg("run").output().unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stdout}\n{stderr}");
    assert_eq!(stdout, expected, "{stderr}");
    let out = oxeon(&game_dir, &runner, 1).arg("build").output().unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stderr}");
    let exe = game_dir
        .join("target")
        .join(format!("fall{}", std::env::consts::EXE_SUFFIX));
    let out = Command::new(&exe)
        .current_dir(&game_dir)
        .env("NO_COLOR", "1")
        .env("OXEON_GAME_HEADLESS", "10")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stdout}\n{stderr}");
    assert_eq!(stdout, expected, "{stderr}");
}

/// While it runs, a change to its source compiles it again, and the game
/// starts again with it, in the same run; a version with errors is
/// reported, and the game keeps running.
#[test]
fn a_change_reloads_the_game() {
    let Some(runner) = runner() else { return };
    let d = fresh("reload");
    game(&d);
    let mut child = oxeon(&d, &runner, 360)
        .arg("run")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let stderr = child.stderr.take().unwrap();
    let errors = std::thread::spawn(move || {
        let mut text = String::new();
        for line in BufReader::new(stderr).lines() {
            text.push_str(&line.unwrap());
            text.push('\n');
        }
        text
    });
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut next = || lines.next().expect("a line").unwrap();
    assert_eq!(next(), "speed 60");
    assert_eq!(next(), "frame 10: y = 90.0");
    // An error: reported, and the game goes on.
    write(
        &d.join("src").join("speed.ox"),
        "pub const SPEED: f32 = 60.0 + oops;\n",
    );
    assert_eq!(next(), "frame 20: y = 80.0");
    std::thread::sleep(Duration::from_millis(600));
    // Still the old version, at its old speed, without starting again.
    let line = next();
    let (frame, y) = line
        .strip_prefix("frame ")
        .and_then(|l| l.split_once(": y = "))
        .unwrap_or_else(|| panic!("{line}"));
    let frame: u32 = frame.parse().unwrap();
    assert!(frame > 20, "{line}");
    assert_eq!(y, format!("{:.1}", 100.0 - frame as f32), "{line}");
    // Fixed: the new version runs, from the start.
    write(
        &d.join("src").join("speed.ox"),
        "pub const SPEED: f32 = 120.0;\n",
    );
    let start = Instant::now();
    while next() != "speed 120" {
        assert!(start.elapsed() < Duration::from_secs(5), "no reload");
    }
    assert_eq!(next(), "frame 10: y = 80.0");
    while lines.next().is_some() {}
    assert!(child.wait().unwrap().success());
    let errors = errors.join().unwrap();
    assert!(
        errors.contains("error[E0425]: cannot find value `oops` in this scope"),
        "{errors}"
    );
    let note = "note: `fall` keeps running its previous version until the errors are fixed";
    let (Some(error), Some(kept), Some(reloaded)) = (
        errors.find("cannot find value `oops`"),
        errors.find(note),
        errors.find("Reloading `fall`"),
    ) else {
        panic!("{errors}");
    };
    assert!(error < kept && kept < reloaded, "{errors}");
}

/// What `oxeon run` refuses before it runs a game.
#[test]
fn what_a_game_cant_have_yet() {
    let d = fresh("refused");
    game(&d);
    let missing = d.join("no-runner").to_string_lossy().into_owned();
    let out = oxeon(&d, &missing, 1).arg("run").output().unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success());
    assert!(
        stderr.contains("`OXEON_GAME_RUNNER` is") && stderr.contains("which isn't a file"),
        "{stderr}"
    );
    // None found: how to get one (not from crates.io, where it isn't yet).
    let out = oxeon(&d, "", 1)
        .env("OXEON_HOME", d.join("home"))
        .env("OXEON_RUNNER_SOURCE", "")
        .arg("run")
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success());
    assert!(
        stderr.contains("oxeon-game, which runs games, isn't installed next to oxeon: build it from a checkout of Oxeon"),
        "{stderr}"
    );
    let manifest = std::fs::read_to_string(d.join("Oxeon.toml")).unwrap();
    write(&d.join("Oxeon.toml"), &format!("{manifest}threads = 2\n"));
    let out = oxeon(&d, &missing, 1).arg("run").output().unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success());
    assert!(
        stderr.contains("a game can't start threads yet: remove `threads` from its `[sandbox]`"),
        "{stderr}"
    );
}

/// `oxeon-game`, outside the workspace, is released with oxeon at the same
/// version (`oxeon run` runs only the runner of its own version), on the
/// workspace's crates of that version.
#[test]
fn the_runner_is_of_this_version() {
    let manifest = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("oxeon-game")
            .join("Cargo.toml"),
    )
    .unwrap();
    let version = env!("CARGO_PKG_VERSION");
    assert!(
        manifest
            .lines()
            .any(|l| l.trim() == format!("version = \"{version}\"")),
        "crates/oxeon-game/Cargo.toml isn't version {version}"
    );
    for line in manifest.lines().filter(|l| l.contains("path = \"../")) {
        assert!(
            line.contains(&format!("version = \"{version}\"")),
            "crates/oxeon-game/Cargo.toml: `{line}` isn't on version {version}"
        );
    }
}

/// A 2x2 picture, as a PNG.
const SQUARE_PNG: &[u8] = &[
    137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 2, 0, 0, 0, 2, 8, 6, 0,
    0, 0, 114, 182, 13, 36, 0, 0, 0, 17, 73, 68, 65, 84, 120, 156, 99, 48, 158, 249, 255, 63, 8,
    51, 192, 24, 0, 94, 230, 11, 41, 22, 232, 89, 138, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96,
    130,
];

/// `oxeon build` makes an executable of a game: the runner with the game
/// at its end, its module's native code, its assets and its bundled files.
/// It runs anywhere, from no folder but the ones it's granted: copied
/// elsewhere, without the package, it runs as `oxeon run` ran it.
#[test]
fn oxeon_build_makes_an_executable_of_a_game() {
    let Some(runner) = runner() else { return };
    let d = fresh("build");
    game(&d);
    let manifest = std::fs::read_to_string(d.join("Oxeon.toml")).unwrap();
    write(
        &d.join("Oxeon.toml"),
        &manifest.replace(
            "name = \"fall\"\n",
            "name = \"fall\"\ninclude = [\"words\"]\n",
        ),
    );
    write(&d.join("words").join("hello.txt"), "hello");
    std::fs::create_dir_all(d.join("assets").join("pictures")).unwrap();
    std::fs::write(
        d.join("assets").join("pictures").join("square.png"),
        SQUARE_PNG,
    )
    .unwrap();
    let main = std::fs::read_to_string(d.join("src").join("main.ox")).unwrap();
    write(
        &d.join("src").join("main.ox"),
        &main
            .replace(
                "fn setup(mut commands: Commands) {",
                "fn setup(mut commands: Commands, assets: Res<AssetServer>) {\n    commands.spawn(Sprite::from_image(assets.load(\"pictures/square.png\")));\n    commands.spawn(Sprite::from_image(assets.load(\"missing.png\")));",
            )
            .replace(
                "println!(\"speed {}\", speed::SPEED);",
                "println!(\"{} {}\", std::fs::read_to_string(\"words/hello.txt\").unwrap(), speed::SPEED);",
            ),
    );
    let out = oxeon(&d, &runner, 1).arg("build").output().unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stderr}");
    let exe = format!("fall{}", std::env::consts::EXE_SUFFIX);
    let built = d.join("target").join(&exe);
    assert!(
        stderr
            .replace('\\', "/")
            .contains(&format!("Wrote target/{exe}")),
        "{stderr}"
    );
    // Elsewhere, with only the folder it writes.
    let elsewhere = fresh("built-elsewhere");
    std::fs::copy(&built, elsewhere.join(&exe)).unwrap();
    std::fs::create_dir_all(elsewhere.join("data")).unwrap();
    let out = Command::new(elsewhere.join(&exe))
        .current_dir(&*elsewhere)
        .env("NO_COLOR", "1")
        .env("OXEON_GAME_HEADLESS", "30")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stdout}\n{stderr}");
    assert_eq!(
        stdout, "hello 60\nframe 10: y = 90.0\nframe 20: y = 80.0\nframe 30: y = 70.0\n",
        "{stderr}"
    );
    assert!(stderr.contains("Path not found: missing.png"), "{stderr}");
    assert!(!stderr.contains("square.png"), "{stderr}");
    assert_eq!(
        std::fs::read_to_string(elsewhere.join("data").join("frames.txt")).unwrap(),
        "30"
    );
    // What it is, without running it.
    let out = Command::new(env!("CARGO_BIN_EXE_oxeon"))
        .arg("inspect")
        .arg(&built)
        .output()
        .unwrap();
    let shown = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{shown}");
    assert!(
        shown.starts_with("game:     fall (`Fall`, 320x240)\n"),
        "{shown}"
    );
    assert!(shown.contains("assets:   1 file (74 bytes)\n"), "{shown}");
    assert!(
        shown.contains("files:    1 file (5 bytes), read-only in words\n"),
        "{shown}"
    );
    assert!(shown.contains("fs:     data (read and write)\n"), "{shown}");
}

/// A fake runner for `platform`: a file with `oxeon-game`'s marker, which
/// is all `oxeon build` reads of a runner for another platform.
fn fake_runner(dir: &Path, platform: &str) -> PathBuf {
    let path = dir.join(format!("oxeon-game-{platform}"));
    let marker = format!(
        "{}-RUNNER v{} format 12 for {platform}\n",
        "OXEON-GAME",
        env!("CARGO_PKG_VERSION")
    );
    std::fs::write(&path, format!("runner\n{marker}")).unwrap();
    path
}

/// `oxeon build --target` builds a game for another platform on a runner
/// for it (`--runner`, until oxeon is released with them to download): its
/// module compiled for that platform. A runner that isn't `oxeon-game`, or
/// is for another platform, is refused, and a program isn't put on
/// `oxeon-game`.
#[test]
fn games_are_built_for_other_platforms() {
    let d = fresh("cross");
    game(&d);
    let (triple, platform) = if cfg!(target_arch = "aarch64") {
        ("x86_64-unknown-linux-gnu", "x86_64-linux")
    } else {
        ("aarch64-unknown-linux-gnu", "aarch64-linux")
    };
    // None to download yet.
    let out = oxeon(&d, "", 1)
        .args(["build", "--target", triple])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success());
    assert!(
        stderr.contains(&format!("there's no game runner for {platform} here, and oxeon {} wasn't released with one to download: give one with `--runner <path>`", env!("CARGO_PKG_VERSION"))),
        "{stderr}"
    );
    let runner = fake_runner(&d, platform);
    let out = oxeon(&d, "", 1)
        .args(["build", "--target", triple, "--runner"])
        .arg(&runner)
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stderr}");
    let built = d.join("target").join(triple).join("fall");
    let out = Command::new(env!("CARGO_BIN_EXE_oxeon"))
        .arg("inspect")
        .arg(&built)
        .output()
        .unwrap();
    let shown = String::from_utf8_lossy(&out.stdout);
    assert!(
        shown.contains(&format!(
            "built by: oxeon {}, for {platform}\nrunner:   oxeon-game {0}, for {platform}\n",
            env!("CARGO_PKG_VERSION")
        )),
        "{shown}"
    );
    // Without `--target`, that runner is for another platform.
    let out = oxeon(&d, "", 1)
        .args(["build", "--runner"])
        .arg(&runner)
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success());
    assert!(
        stderr.contains(&format!("is for {platform}, not ")),
        "{stderr}"
    );
    // A runner for programs isn't one for games, nor a game's for programs.
    let standalone = d.join("oxeon-standalone");
    std::fs::write(
        &standalone,
        format!(
            "{}-RUNNER v{} format 12 for {platform}\n",
            "OXEON-STANDALONE",
            env!("CARGO_PKG_VERSION")
        ),
    )
    .unwrap();
    let out = oxeon(&d, "", 1)
        .args(["build", "--target", triple, "--runner"])
        .arg(&standalone)
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success());
    assert!(
        stderr.contains("isn't an oxeon-game runner, which games are put on"),
        "{stderr}"
    );
    let program = fresh("cross-program");
    write(&program.join("Oxeon.toml"), "[package]\nname = \"hello\"\n");
    write(
        &program.join("src").join("main.ox"),
        "fn main() {\n    println!(\"hello\");\n}\n",
    );
    let both = fake_runner(&program, platform);
    let text = std::fs::read_to_string(&both).unwrap();
    std::fs::write(
        &both,
        format!("{text}{}", std::fs::read_to_string(&standalone).unwrap()),
    )
    .unwrap();
    let out = oxeon(&program, "", 1)
        .args(["build", "--target", triple, "--runner"])
        .arg(&both)
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success());
    assert!(
        stderr.contains("isn't an oxeon-standalone runner, which programs are put on"),
        "{stderr}"
    );
}

/// `dodge`'s recorded session: a round lost at a score of 2 (under the best
/// score it starts with, 5), `Space`, and a round of 11, the new best. The
/// arrow keys move the square, against the left wall at first.
const DODGE_KEYS: &str = "40-90:ArrowLeft 150-260:ArrowRight 400:Space 430-480:ArrowLeft 540-600:ArrowRight 660-700:ArrowLeft";
const DODGE_FRAMES: u64 = 1200;

/// A copy of `dodge`'s package (examples/programs/dodge), its Rust build's
/// path to `oxeon-game` made absolute, its best score 5.
fn dodge_copy(name: &str) -> Fresh {
    let d = fresh(name);
    let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/programs/dodge");
    for file in ["Oxeon.toml", "Cargo.toml", "Cargo.lock", "src/main.ox"] {
        std::fs::create_dir_all(d.join(file).parent().unwrap()).unwrap();
        std::fs::copy(from.join(file), d.join(file)).unwrap();
    }
    let game = Path::new(env!("CARGO_MANIFEST_DIR")).join("../oxeon-game");
    let toml = std::fs::read_to_string(d.join("Cargo.toml"))
        .unwrap()
        .replace(
            "\"../../../crates/oxeon-game\"",
            &format!("\"{}\"", game.to_string_lossy().replace('\\', "/")),
        );
    std::fs::write(d.join("Cargo.toml"), toml).unwrap();
    write(&d.join("data").join("best.txt"), "5");
    d
}

/// `dodge`'s session headless: the environment for `command`.
fn dodge_session(command: &mut Command) -> &mut Command {
    command
        .env("NO_COLOR", "1")
        .env("OXEON_GAME_HEADLESS", DODGE_FRAMES.to_string())
        .env("OXEON_GAME_KEYS", DODGE_KEYS)
        .env("OXEON_GAME_SNAPSHOTS", "1")
        .env("DODGE_SEED", "7")
}

/// Runs `command` to the end within `secs`, or kills it and fails with what it
/// printed so far (a hung child must not hang the job until its time limit).
fn output_within(what: &str, command: &mut Command, secs: u64) -> std::process::Output {
    use std::io::Read;
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let drain = |mut pipe: Box<dyn Read + Send>| {
        let buf = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let shared = buf.clone();
        std::thread::spawn(move || {
            let mut chunk = [0u8; 8192];
            while let Ok(n) = pipe.read(&mut chunk) {
                if n == 0 {
                    break;
                }
                shared.lock().unwrap().extend_from_slice(&chunk[..n]);
            }
        });
        buf
    };
    let out = drain(Box::new(child.stdout.take().unwrap()));
    let err = drain(Box::new(child.stderr.take().unwrap()));
    let start = std::time::Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break Some(status);
        }
        if start.elapsed().as_secs() >= secs {
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    // The reader threads end at EOF; a grandchild holding a pipe open must
    // not hold us: give them a moment, then take what they have.
    std::thread::sleep(std::time::Duration::from_millis(300));
    let stdout = out.lock().unwrap().clone();
    let stderr = err.lock().unwrap().clone();
    let Some(status) = status else {
        panic!(
            "{what} didn't finish in {secs} s and was killed\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&stdout),
            String::from_utf8_lossy(&stderr)
        );
    };
    std::process::Output {
        status,
        stdout,
        stderr,
    }
}

/// What a run printed (its snapshots), after it succeeded.
fn snapshots(what: &str, out: std::process::Output) -> String {
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{what}: {stdout}\n{stderr}");
    stdout
}

/// Program 8: `dodge`, a game written in Oxeon, plays the same in each of
/// its builds: `oxeon run`, the executable `oxeon build` makes, and its
/// Rust build (Cargo, on Bevy and `oxeon-game`'s harness). Each runs
/// headless for the same frames with the same keys and seed, and prints
/// the world at every frame: each entity's position and text. The three
/// logs are the same, and each keeps the same best score.
#[test]
fn dodge_plays_as_its_rust_build() {
    let Some(runner) = runner() else { return };
    // `oxeon run`'s and the built game's runs at once (each takes
    // 1200 frames at 60 a second), while Cargo builds the Rust one.
    let ran = dodge_copy("dodge-run");
    let mut run = oxeon(&ran, &runner, DODGE_FRAMES);
    dodge_session(run.arg("run"));
    let run = std::thread::spawn(move || output_within("oxeon run", &mut run, 300));
    let built = dodge_copy("dodge-built");
    let out = output_within(
        "oxeon build",
        oxeon(&built, &runner, DODGE_FRAMES).arg("build"),
        900,
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let exe = built
        .join("target")
        .join(format!("dodge{}", std::env::consts::EXE_SUFFIX));
    let mut built_run = Command::new(&exe);
    dodge_session(&mut built_run).current_dir(&*built);
    let built_run =
        std::thread::spawn(move || output_within("the built game", &mut built_run, 300));

    // Cargo's build, beside the runner's (its Bevy the same), as CI's
    // `game` job and scripts/check.sh build it.
    let rust = dodge_copy("dodge-rust");
    let runner_dir = Path::new(&runner).parent().unwrap();
    let target = if runner_dir.ends_with("debug") {
        runner_dir.parent().unwrap().to_path_buf()
    } else {
        PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("dodge")
    };
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_owned());
    let out = output_within(
        "cargo build",
        Command::new(cargo)
            .args(["build", "--locked", "--quiet", "--target-dir"])
            .arg(&target)
            .current_dir(&*rust),
        3600,
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let rust_exe = target
        .join("debug")
        .join(format!("dodge{}", std::env::consts::EXE_SUFFIX));
    let mut rust_run = Command::new(rust_exe);
    dodge_session(&mut rust_run).current_dir(&*rust);
    let rust_log = snapshots(
        "the Rust build",
        output_within("the Rust build's run", &mut rust_run, 300),
    );
    let run_log = snapshots("oxeon run", run.join().unwrap());
    let built_log = snapshots("oxeon build", built_run.join().unwrap());

    // The session is what it says: two rounds, the second the best.
    let last = rust_log
        .rsplit("frame ")
        .next()
        .unwrap_or_default()
        .to_owned();
    assert!(
        last.starts_with("1200:\n")
            && last.contains("\"score 11   best 11\\ncaught! Space to play again\""),
        "{last}"
    );
    assert!(
        rust_log.contains("\"score 2   best 5\\ncaught! Space to play again\""),
        "{rust_log}"
    );
    // Frame by frame, the same.
    for (what, log) in [("oxeon run", &run_log), ("oxeon build", &built_log)] {
        let diverges = log
            .split("frame ")
            .zip(rust_log.split("frame "))
            .find(|(a, b)| a != b);
        if let Some((ours, rust)) = diverges {
            panic!("{what} isn't the Rust build at frame {ours}\nthe Rust build's: frame {rust}");
        }
        assert_eq!(log.len(), rust_log.len(), "{what}");
    }
    for d in [&ran, &built, &rust] {
        assert_eq!(
            std::fs::read_to_string(d.join("data").join("best.txt")).unwrap(),
            "11"
        );
    }
}
