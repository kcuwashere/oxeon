//! `oxeon run` for games (packages with `[game]`): compiled by `oxeon`,
//! run by `oxeon-game`, and compiled again and reloaded when their source
//! changes. The tests that run a game need the runner, which is built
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
