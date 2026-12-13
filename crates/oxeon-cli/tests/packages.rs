//! Packages and workspaces: `oxeon new`, `init`, and `check`, `build`,
//! `run` and `fmt` without a file.

use std::path::{Path, PathBuf};
use std::process::Command;

/// A fresh, empty folder, removed when the test is done (built
/// executables make each one large).
fn fresh(name: &str) -> Fresh {
    let dir = std::env::temp_dir().join(format!("oxeon-packages-{name}-{}", std::process::id()));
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

/// Runs `oxeon ARGS` in `dir`: success, stdout, stderr.
fn oxeon(dir: &Path, args: &[&str]) -> (bool, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_oxeon"))
        .current_dir(dir)
        .args(args)
        .env("NO_COLOR", "1")
        .output()
        .expect("oxeon runs");
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

#[test]
fn new_makes_a_package_that_runs() {
    let d = fresh("new");
    let (ok, _, err) = oxeon(&d, &["new", "hello-world"]);
    assert!(ok, "{err}");
    let pkg = d.join("hello-world");
    assert_eq!(
        std::fs::read_to_string(pkg.join("Oxeon.toml")).unwrap(),
        "[package]\nname = \"hello-world\"\nversion = \"0.1.0\"\n\n[dependencies]\n"
    );
    assert!(pkg.join("src/main.ox").is_file());
    assert_eq!(
        std::fs::read_to_string(pkg.join(".gitignore")).unwrap(),
        "/target\n"
    );
    // From the package, or a folder inside it.
    let (ok, out, err) = oxeon(&pkg.join("src"), &["run"]);
    assert!(ok, "{err}");
    assert_eq!(out, "Hello, world!\n");
    let (ok, _, err) = oxeon(&pkg, &["build", "--wasm"]);
    assert!(ok, "{err}");
    assert!(pkg.join("target/hello-world.wasm").is_file());
    // A folder that exists isn't overwritten.
    let (ok, _, err) = oxeon(&d, &["new", "hello-world"]);
    assert!(!ok);
    assert!(err.contains("already exists"), "{err}");
    // Names are checked.
    let (ok, _, err) = oxeon(&d, &["new", "2d"]);
    assert!(!ok);
    assert!(err.contains("isn't a valid package name"), "{err}");
}

#[test]
fn init_keeps_existing_code() {
    let d = fresh("init");
    write(
        &d.join("src/main.ox"),
        "fn main() {\n    println!(\"mine\");\n}\n",
    );
    let (ok, _, err) = oxeon(&d, &["init", "--name", "mine"]);
    assert!(ok, "{err}");
    let (ok, out, err) = oxeon(&d, &["run"]);
    assert!(ok, "{err}");
    assert_eq!(out, "mine\n");
    let (ok, _, err) = oxeon(&d, &["init"]);
    assert!(!ok);
    assert!(err.contains("already has an `Oxeon.toml`"), "{err}");
}

/// A workspace: `app` (a program using `shapes`), `shapes` (a library with
/// a module), and `tool` (another program).
fn workspace(name: &str) -> Fresh {
    let d = fresh(name);
    write(
        &d.join("Oxeon.toml"),
        "[workspace]\nmembers = [\"crates/*\"]\n\n[sandbox]\nfuel = 100000\n",
    );
    write(
        &d.join("crates/app/Oxeon.toml"),
        "[package]\nname = \"app\"\n\n[dependencies]\nshapes = { path = \"../shapes\" }\n",
    );
    write(
        &d.join("crates/app/src/main.ox"),
        "use shapes::area;\n\nfn main() {\n    println!(\"{}\", area::square(4));\n}\n",
    );
    write(
        &d.join("crates/shapes/Oxeon.toml"),
        "[package]\nname = \"shapes\"\n",
    );
    write(&d.join("crates/shapes/src/lib.ox"), "pub mod area;\n");
    write(
        &d.join("crates/shapes/src/area.ox"),
        "pub fn square(side: i32) -> i32 {\n    side * side\n}\n",
    );
    write(
        &d.join("crates/tool/Oxeon.toml"),
        "[package]\nname = \"tool\"\n",
    );
    write(
        &d.join("crates/tool/src/main.ox"),
        "fn main() {\n    println!(\"tool\");\n}\n",
    );
    d
}

#[test]
fn workspaces() {
    let d = workspace("ws");
    let (ok, _, err) = oxeon(&d, &["check"]);
    assert!(ok, "{err}");
    // Two programs: `run` needs `-p`, or a member's folder.
    let (ok, _, err) = oxeon(&d, &["run"]);
    assert!(!ok);
    assert!(err.contains("Choose one with `-p`: app, tool"), "{err}");
    let (ok, out, err) = oxeon(&d, &["run", "-p", "app"]);
    assert!(ok, "{err}");
    assert_eq!(out, "16\n");
    let (ok, out, err) = oxeon(&d.join("crates/tool"), &["run"]);
    assert!(ok, "{err}");
    assert_eq!(out, "tool\n");
    // One `target` folder, in the workspace.
    let (ok, _, err) = oxeon(&d, &["build", "--wasm"]);
    assert!(ok, "{err}");
    assert!(d.join("target/app.wasm").is_file());
    assert!(d.join("target/tool.wasm").is_file());
    // The workspace's `[sandbox]` applies to its members.
    let (ok, _, err) = oxeon(&d, &["run", "-p", "app", "--stats"]);
    assert!(ok, "{err}");
    assert!(err.contains("fuel: 100000;"), "{err}");
}

#[test]
fn a_library_with_errors_is_reported_once() {
    let d = workspace("errors");
    write(
        &d.join("crates/shapes/src/area.ox"),
        "pub fn square(side: i32) -> i32 {\n    side * sid\n}\n",
    );
    let (ok, _, err) = oxeon(&d, &["build", "--wasm"]);
    assert!(!ok);
    assert_eq!(err.matches("cannot find value `sid`").count(), 1, "{err}");
    let at = ["crates", "shapes", "src", "area.ox:2:12"].join(std::path::MAIN_SEPARATOR_STR);
    assert!(err.contains(&format!("--> {at}")), "{err}");
    assert!(err.contains("Skipping app (`shapes` has errors)"), "{err}");
    // `tool` doesn't use it.
    assert!(d.join("target/tool.wasm").is_file());
}

#[test]
fn fmt_formats_the_packages_files() {
    let d = workspace("fmt");
    write(
        &d.join("crates/shapes/src/area.ox"),
        "pub fn square(side:i32)->i32{side*side}\n",
    );
    let (ok, out, _) = oxeon(&d, &["fmt", "--check"]);
    assert!(!ok);
    // `crates/shapes/src/area.ox`, with the platform's separators.
    assert_eq!(
        Path::new(out.trim()),
        Path::new("crates/shapes/src/area.ox")
    );
    let (ok, _, err) = oxeon(&d, &["fmt"]);
    assert!(ok, "{err}");
    assert_eq!(
        std::fs::read_to_string(d.join("crates/shapes/src/area.ox")).unwrap(),
        "pub fn square(side: i32) -> i32 {\n    side * side\n}\n"
    );
}

#[test]
fn problems_with_the_manifest() {
    let d = fresh("manifest");
    write(
        &d.join("Oxeon.toml"),
        "[package]\nname = \"x\"\n[dependencies]\nfoo = \"1.0\"\n",
    );
    write(&d.join("src/main.ox"), "fn main() {}\n");
    let (ok, _, err) = oxeon(&d, &["build"]);
    assert!(!ok);
    assert!(
        err.contains(
            "Oxeon.toml: dependency `foo`: dependencies from a registry aren't supported yet"
        ),
        "{err}"
    );

    let d = fresh("none");
    let (ok, _, err) = oxeon(&d, &["build"]);
    assert!(!ok);
    assert!(err.contains("could not find `Oxeon.toml`"), "{err}");
}

#[test]
fn a_file_still_works_on_its_own() {
    let d = fresh("file");
    write(
        &d.join("prog.ox"),
        "mod util;\n\nfn main() {\n    util::hi();\n}\n",
    );
    write(
        &d.join("util.ox"),
        "pub fn hi() {\n    println!(\"hi\");\n}\n",
    );
    // `main` by default.
    let (ok, out, err) = oxeon(&d, &["run", "prog.ox"]);
    assert!(ok, "{err}");
    assert_eq!(out, "hi\n");
}

#[test]
fn build_makes_a_standalone_executable() {
    let d = workspace("exe");
    write(
        &d.join("crates/app/Oxeon.toml"),
        "[package]\nname = \"app\"\n\n[dependencies]\nshapes = { path = \"../shapes\" }\n\n[sandbox]\nseed = 3\n",
    );
    write(
        &d.join("crates/app/src/main.ox"),
        "use shapes::area;\n\nfn main() {\n    let r: u32 = rand::random_range(0..1000);\n    println!(\"{} {r}\", area::square(4));\n    loop {}\n}\n",
    );
    let (ok, _, err) = oxeon(&d, &["build", "-p", "app"]);
    assert!(ok, "{err}");
    let exe = d.join(format!("target/app{}", std::env::consts::EXE_SUFFIX));
    assert!(err.contains("Wrote target"), "{err}");
    // It runs anywhere, with the package's sandbox: its seed, and the
    // default fuel, which `loop {}` runs out of.
    let run = |dir: &Path| {
        let out = Command::new(&exe)
            .current_dir(dir)
            .output()
            .expect("it runs");
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };
    let (code, out, err) = run(&std::env::temp_dir());
    assert_eq!(code, Some(101), "{err}");
    assert!(out.starts_with("16 "), "{out}");
    assert!(err.contains("app: ") && err.contains("fuel"), "{err}");
    // The same seed, the same numbers.
    let (_, again, _) = run(&d);
    assert_eq!(out, again);
}

/// `[profile] overflow-checks`: arithmetic panics on overflow, as in
/// Rust's debug builds, unless the package (or else its workspace) says
/// `false`; then it wraps, as in release builds.
#[test]
fn overflow_checks_follow_the_profile() {
    let d = workspace("overflow");
    write(
        &d.join("crates/tool/src/main.ox"),
        "fn main() {\n    let x: u8 = \"255\".parse().unwrap();\n    println!(\"{}\", x + 1);\n}\n",
    );
    let file = "crates/tool/src/main.ox";
    let (ok, _, err) = oxeon(&d, &["run", "-p", "tool"]);
    assert!(!ok);
    assert!(err.contains("attempt to add with overflow"), "{err}");
    // The workspace's setting applies to its members, and to their files.
    write(
        &d.join("Oxeon.toml"),
        "[workspace]\nmembers = [\"crates/*\"]\n\n[profile]\noverflow-checks = false\n",
    );
    let (ok, out, err) = oxeon(&d, &["run", "-p", "tool"]);
    assert!(ok, "{err}");
    assert_eq!(out, "0\n");
    let (ok, out, err) = oxeon(&d, &["run", file]);
    assert!(ok, "{err}");
    assert_eq!(out, "0\n");
    // A member's own setting comes first.
    write(
        &d.join("crates/tool/Oxeon.toml"),
        "[package]\nname = \"tool\"\n\n[profile]\noverflow-checks = true\n",
    );
    for args in [&["run", "-p", "tool"][..], &["run", file]] {
        let (ok, _, err) = oxeon(&d, args);
        assert!(!ok, "{args:?}");
        assert!(
            err.contains("attempt to add with overflow"),
            "{args:?}: {err}"
        );
    }
    // Other keys are refused, as `[profile]` has only this one.
    write(
        &d.join("crates/tool/Oxeon.toml"),
        "[package]\nname = \"tool\"\n\n[profile]\nopt-level = 3\n",
    );
    let (ok, _, err) = oxeon(&d, &["run", "-p", "tool"]);
    assert!(!ok);
    assert!(err.contains("opt-level"), "{err}");
}

#[test]
fn experimental_features_are_checked() {
    let d = fresh("features");
    write(
        &d.join("Oxeon.toml"),
        "[package]\nname = \"x\"\nexperimental = [\"hyperdrive\"]\n",
    );
    write(&d.join("src/main.ox"), "fn main() {}\n");
    let (ok, _, err) = oxeon(&d, &["check"]);
    assert!(!ok);
    assert!(
        err.contains("unknown feature `hyperdrive` (enabled in Oxeon.toml or with --experimental)"),
        "{err}"
    );
    write(&d.join("Oxeon.toml"), "[package]\nname = \"x\"\n");
    let (ok, _, err) = oxeon(&d, &["check", "--experimental", "warp"]);
    assert!(!ok);
    assert!(err.contains("unknown feature `warp`"), "{err}");
    write(&d.join("src/main.ox"), "#![feature(warp)]\nfn main() {}\n");
    let (ok, _, err) = oxeon(&d, &["check"]);
    assert!(!ok);
    let at = ["src", "main.ox:1:12"].join(std::path::MAIN_SEPARATOR_STR);
    assert!(err.contains(&at), "{err}");
}

/// `[package] kind = "mod"`: the package is checked as a mod, which can't
/// reach the operating system; a program (the default) can.
#[test]
fn a_mod_package_is_refused_the_operating_system() {
    let d = fresh("mod-kind");
    write(&d.join("Oxeon.toml"), "[package]\nname = \"m\"\n");
    write(
        &d.join("src/lib.ox"),
        "pub fn count() -> usize {\n    std::env::args().count()\n}\n",
    );
    let (ok, _, err) = oxeon(&d, &["check"]);
    assert!(ok, "{err}");
    write(
        &d.join("Oxeon.toml"),
        "[package]\nname = \"m\"\nkind = \"mod\"\n",
    );
    let (ok, _, err) = oxeon(&d, &["check"]);
    assert!(!ok);
    assert!(
        err.contains(
            "`std::env` isn't available to mods: they reach the game only through its systems"
        ),
        "{err}"
    );
    let at = ["src", "lib.ox:2:10"].join(std::path::MAIN_SEPARATOR_STR);
    assert!(err.contains(&at), "{err}");
    write(
        &d.join("Oxeon.toml"),
        "[package]\nname = \"m\"\nkind = \"plugin\"\n",
    );
    let (ok, _, err) = oxeon(&d, &["check"]);
    assert!(!ok);
    assert!(err.contains("plugin"), "{err}");
}

/// An editor plugin (a mod package with `[editor]`) is checked with the
/// `editor` library and the editor app's bindings, as the app builds it:
/// `editor::` resolves, `editor::Theme` and the events too, and every
/// function compiles. Without `[editor]` it's an unresolved path, as
/// `rustc` says of a crate that isn't a dependency.
#[test]
fn an_editor_plugin_is_checked_with_the_editor_library() {
    let d = fresh("editor-library");
    write(
        &d.join("src/lib.ox"),
        "pub fn entities(session: u32) -> usize {\n    \
         match editor::world::entities(session) {\n        \
         Ok(v) => v.len(),\n        \
         Err(e) => e.code.len(),\n    }\n}\n\n\
         pub fn ping() -> Result<editor::Json, editor::Error> {\n    \
         editor::call_text(\"{\\\"call\\\": \\\"log.list\\\"}\")\n}\n\n\
         fn paint(theme: Res<editor::Theme>, mut q: Query<&mut BackgroundColor>) {\n    \
         for mut b in &mut q {\n        b.0 = theme.surface;\n    }\n    \
         info!(\"{} {}\", theme.name, theme.space.len());\n}\n\n\
         fn on_edit(e: On<editor::EditApplied>) {\n    info!(\"{}\", e.n);\n}\n\n\
         pub fn plugin(app: &mut App) {\n    \
         app.add_systems(Update, paint);\n    app.add_observer(on_edit);\n}\n",
    );
    write(
        &d.join("Oxeon.toml"),
        "[package]\nname = \"p\"\nkind = \"mod\"\n\n[editor]\napi = 0\n",
    );
    let (ok, _, err) = oxeon(&d, &["check"]);
    assert!(ok, "{err}");
    assert!(!err.contains("note: `"), "{err}");
    // A game's bindings don't apply to it: refused, not ignored.
    let (ok, _, err) = oxeon(&d, &["build", "--bindings", "b.ox"]);
    assert!(!ok && err.contains("`--bindings` doesn't apply"), "{err}");
    write(
        &d.join("Oxeon.toml"),
        "[package]\nname = \"p\"\nkind = \"mod\"\n",
    );
    let (ok, _, err) = oxeon(&d, &["check"]);
    assert!(!ok);
    assert!(err.contains("error[E0433]"), "{err}");
    assert!(err.contains("`editor`"), "{err}");
}

/// The editor's example plugins (`editor/examples/`, which observe its
/// events by their bare names and read its `Theme`) check clean, with
/// nothing left out, against the editor app's bindings.
#[test]
fn the_editor_examples_check_clean() {
    let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../editor/examples");
    let mut n = 0;
    for entry in std::fs::read_dir(&examples).unwrap().flatten() {
        if !entry.path().join("Oxeon.toml").exists() {
            continue;
        }
        let (ok, _, err) = oxeon(&entry.path(), &["check"]);
        assert!(ok, "{}: {err}", entry.path().display());
        assert!(
            !err.contains("note: `"),
            "{}: {err}",
            entry.path().display()
        );
        n += 1;
    }
    assert!(n >= 4, "{n} examples");
}

/// A mod package is a game's mod, as a Bevy plugin crate is a library: its
/// `src/lib.ox` has `plugin(app)`, and sees Bevy's names and the game's
/// types (the `oxeon-bindings.ox` the game writes, in the package's folder
/// or one above). It depends on packages as Cargo's do, a mod on another
/// mod too, and `oxeon build` writes `target/<name>.wasm`, the one module
/// the game loads, with its dependencies' code compiled in. What a mod
/// depends on is a mod's code: it can't name the operating system either.
#[test]
fn a_mod_package_builds_a_module_with_its_dependencies() {
    let d = fresh("mod-deps");
    write(
        &d.join("oxeon-bindings.ox"),
        "/// The game's `Health`.\npub struct Health {\n    pub current: f32,\n}\n",
    );
    // A mod others build on: its `plugin` and its functions.
    write(
        &d.join("common/Oxeon.toml"),
        "[package]\nname = \"common\"\nkind = \"mod\"\n",
    );
    write(
        &d.join("common/src/lib.ox"),
        "#[derive(Component)]\npub struct Regen(pub f32);\n\npub fn amount(per_sec: f32, dt: f32) -> f32 {\n    per_sec * dt\n}\n\nfn floor(mut q: Query<&mut Health>) {\n    for mut h in &mut q {\n        h.current = h.current.max(1.0);\n    }\n}\n\npub fn plugin(app: &mut App) {\n    app.add_systems(Update, floor);\n}\n",
    );
    // A plain library.
    write(&d.join("util/Oxeon.toml"), "[package]\nname = \"util\"\n");
    write(
        &d.join("util/src/lib.ox"),
        "pub fn twice(x: f32) -> f32 {\n    x * 2.0\n}\n",
    );
    write(
        &d.join("heal/Oxeon.toml"),
        "[package]\nname = \"heal\"\nkind = \"mod\"\n\n[dependencies]\ncommon = { path = \"../common\" }\nutil = { path = \"../util\" }\n",
    );
    write(
        &d.join("heal/src/lib.ox"),
        "use common::amount;\n\nfn heal(time: Res<Time>, mut q: Query<&mut Health>) {\n    for mut h in &mut q {\n        h.current += util::twice(amount(1.0, time.delta_secs()));\n    }\n}\n\npub fn plugin(app: &mut App) {\n    common::plugin(app);\n    app.add_systems(Update, heal);\n}\n",
    );
    let heal = d.join("heal");
    let (ok, _, err) = oxeon(&heal, &["check"]);
    assert!(ok, "{err}");
    let (ok, _, err) = oxeon(&heal, &["build"]);
    assert!(ok, "{err}");
    let wasm = heal.join("target").join("heal.wasm");
    assert!(
        err.contains(&format!(
            "Wrote {}",
            ["target", "heal.wasm"].join(std::path::MAIN_SEPARATOR_STR)
        )),
        "{err}"
    );
    // The shared names a game loading it must allow: `common`'s, whose
    // types it has, not `util`'s, which has none.
    assert!(
        err.contains("a game loading it allows that with `OxeonPlugin { precompiled_shared: vec![\"common@0.0.0#"),
        "{err}"
    );
    assert!(!err.contains("util@"), "{err}");
    let module = std::fs::read(&wasm).unwrap();
    assert_eq!(&module[..4], b"\0asm");
    // The game's types are needed: without them, `Health` is unknown.
    std::fs::remove_file(d.join("oxeon-bindings.ox")).unwrap();
    let (ok, _, err) = oxeon(&heal, &["check"]);
    assert!(!ok);
    assert!(err.contains("cannot find type `Health`"), "{err}");
    // Given with `--bindings` instead.
    write(
        &d.join("game/bindings.ox"),
        "pub struct Health {\n    pub current: f32,\n}\n",
    );
    let (ok, _, err) = oxeon(&heal, &["build", "--bindings", "../game/bindings.ox"]);
    assert!(ok, "{err}");
    // A library that names the operating system is fine in a program, and
    // refused in a mod, where it's named.
    write(
        &d.join("util/src/lib.ox"),
        "pub fn twice(x: f32) -> f32 {\n    x * std::env::args().count() as f32\n}\n",
    );
    let (ok, _, err) = oxeon(&d.join("util"), &["check"]);
    assert!(ok, "{err}");
    let (ok, _, err) = oxeon(&heal, &["build", "--bindings", "../game/bindings.ox"]);
    assert!(!ok);
    assert!(
        err.contains(
            "`std::env` isn't available to mods: they reach the game only through its systems"
        ),
        "{err}"
    );
    let at = ["util", "src", "lib.ox:2:14"].join(std::path::MAIN_SEPARATOR_STR);
    assert!(err.contains(&at), "{err}");
}

/// `[game]`: the package is a Bevy game. `oxeon check` checks its root
/// module, `src/main.ox`, as a mod with Bevy's built-ins bound, which may
/// reach the operating system as a program does, and needs `plugin`;
/// `oxeon test` runs its tests.
#[test]
fn a_game_package_is_checked_with_bevys_builtins() {
    let d = fresh("game");
    let manifest = "[package]\nname = \"dodge\"\n\n[game]\ntitle = \"Dodge\"\nwidth = 480\nheight = 640\n\n[sandbox]\nfs = { read = [\"data\"], write = [\"data\"] }\n";
    write(&d.join("Oxeon.toml"), manifest);
    let main = r#"use bevy::prelude::*;
use bevy::prelude::{Query, Res, Update, With};
use std::fs;

mod rules;

#[derive(Component)]
struct Player;

#[derive(Resource, Default)]
struct Score {
    now: u32,
    best: u32,
}

pub fn plugin(app: &mut App) {
    app.init_resource::<Score>()
        .add_systems(Startup, setup)
        .add_systems(Update, (steer, keep_score).chain());
}

fn setup(mut commands: Commands, mut score: ResMut<Score>) {
    commands.spawn(Camera2d);
    commands.spawn((
        Player,
        Sprite::from_color(Color::srgb(0.2, 0.7, 0.9), Vec2::splat(rules::SIZE)),
        Transform::from_xyz(0.0, -280.0, 0.0),
    ));
    commands.spawn((Text2d::new("0"), TextColor(Color::WHITE)));
    score.best = fs::read_to_string("data/best.txt")
        .ok()
        .and_then(|t| t.trim().parse().ok())
        .unwrap_or(0);
}

fn steer(keys: Res<ButtonInput<KeyCode>>, time: Res<Time>, mut q: Query<&mut Transform, With<Player>>) {
    for mut t in &mut q {
        if keys.pressed(KeyCode::ArrowLeft) {
            t.translation.x -= rules::SPEED * time.delta_secs();
        }
        t.translation.x = rules::clamp(t.translation.x);
    }
}

fn keep_score(mut score: ResMut<Score>, mut text: Query<&mut Text2d>) {
    score.now += 1;
    if score.now > score.best {
        score.best = score.now;
        let _ = fs::write("data/best.txt", score.best.to_string());
    }
    for mut t in &mut text {
        t.0 = format!("{} (best {})", score.now, score.best);
    }
}
"#;
    write(&d.join("src/main.ox"), main);
    std::fs::create_dir_all(d.join("data")).unwrap();
    write(
        &d.join("src/rules.ox"),
        "use bevy::prelude::*;\n\npub const SIZE: f32 = 32.0;\npub const SPEED: f32 = 300.0;\n\npub fn clamp(x: f32) -> f32 {\n    x.clamp(-224.0, 224.0)\n}\n\npub fn start() -> Transform {\n    Transform::from_xyz(0.0, -280.0, 0.0)\n}\n\n#[cfg(test)]\nmod tests {\n    use super::*;\n\n    #[test]\n    fn clamps() {\n        assert_eq!(clamp(500.0), 224.0);\n        assert_eq!(start().translation.y, -280.0);\n    }\n}\n",
    );
    let (ok, _, err) = oxeon(&d, &["check"]);
    assert!(ok, "{err}");
    // A file of it alone too.
    let (ok, _, err) = oxeon(
        &d,
        &["check", &d.join("src").join("main.ox").to_string_lossy()],
    );
    assert!(ok && !err.contains("isn't compiled"), "{err}");
    let (ok, out, err) = oxeon(&d, &["test"]);
    assert!(ok, "{out}{err}");
    assert!(out.contains("test rules::tests::clamps ... ok"), "{out}");
    // Without `[game]`, it's a program, which has no Bevy.
    write(&d.join("Oxeon.toml"), "[package]\nname = \"dodge\"\n");
    let (ok, _, err) = oxeon(&d, &["check"]);
    assert!(!ok);
    assert!(err.contains("cannot find type `Commands`"), "{err}");
    write(&d.join("Oxeon.toml"), manifest);
    // Errors in it, with Bevy's names checked.
    write(
        &d.join("src/main.ox"),
        &main.replace("Sprite::from_color", "Sprite::from_colour"),
    );
    let (ok, _, err) = oxeon(&d, &["check"]);
    assert!(!ok);
    assert!(
        err.contains("no function or associated item named `from_colour` found for `Sprite`"),
        "{err}"
    );
    // Its root module adds its systems with `plugin`.
    write(
        &d.join("src/main.ox"),
        &main.replace(
            "pub fn plugin(app: &mut App)",
            "pub fn build(app: &mut App)",
        ),
    );
    let (ok, _, err) = oxeon(&d, &["check"]);
    assert!(!ok);
    assert!(
        err.contains("`plugin` function not found in the game's root module"),
        "{err}"
    );
    write(
        &d.join("src/main.ox"),
        &main.replace("pub fn plugin(app: &mut App)", "pub fn plugin(app: &App)"),
    );
    let (ok, _, err) = oxeon(&d, &["check"]);
    assert!(!ok);
    assert!(
        err.contains("the game's `plugin` function takes the app, `&mut App`, and returns nothing"),
        "{err}"
    );
    write(&d.join("src/main.ox"), main);
    // `oxeon build --wasm` writes its module, with its metadata for the
    // runner's bindings (`oxeon run` and executables: tests/games.rs).
    let (ok, _, err) = oxeon(&d, &["build", "--wasm"]);
    assert!(ok, "{err}");
    let wasm = std::fs::read(d.join("target").join("dodge.wasm")).unwrap();
    assert!(wasm.starts_with(b"\0asm"));
    assert!(wasm.windows(5).any(|w| w == b"oxeon"));
    // What `[game]` can't have.
    let bad = [
        ("kind = \"mod\"\n", "", "is a game, not a mod"),
        ("", "[run]\nfps = 30\n", "remove `[run]`"),
        (
            "",
            "",
            "`[game] width` is the window's size in pixels, from 1 to 16384, not 0",
        ),
        ("", "", "`[game] assets` is a folder in the package"),
    ];
    for (i, (package, table, message)) in bad.into_iter().enumerate() {
        let game = match i {
            2 => "[game]\nwidth = 0\n",
            3 => "[game]\nassets = \"../art\"\n",
            _ => "[game]\n",
        };
        write(
            &d.join("Oxeon.toml"),
            &format!("[package]\nname = \"dodge\"\n{package}\n{game}{table}"),
        );
        let (ok, _, err) = oxeon(&d, &["check"]);
        assert!(!ok);
        assert!(err.contains(message), "{err}");
    }
    write(&d.join("Oxeon.toml"), manifest);
    std::fs::remove_file(d.join("src").join("main.ox")).unwrap();
    write(&d.join("src").join("lib.ox"), "pub fn f() {}\n");
    let (ok, _, err) = oxeon(&d, &["check"]);
    assert!(!ok);
    assert!(err.contains("the game has no `src/main.ox`"), "{err}");
}

/// A program ends as a Rust program does: `main` returning `Err` prints
/// `Error: ` and its `Debug` text with status 1, and
/// `std::process::exit(code)` exits with that code, with `oxeon run` and
/// as an executable.
#[test]
fn programs_exit_as_rust_programs_do() {
    let d = fresh("exit");
    let status = |args: &[&str], exe: Option<&Path>| {
        let mut command = match exe {
            Some(exe) => Command::new(exe),
            None => Command::new(env!("CARGO_BIN_EXE_oxeon")),
        };
        let out = command
            .current_dir(&*d)
            .args(args)
            .output()
            .expect("it runs");
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };
    write(
        &d.join("fails.ox"),
        "fn main() -> Result<(), String> {\n    println!(\"start\");\n    let n = 3;\n    if n > 2 {\n        return Err(format!(\"{n} is too big\"));\n    }\n    Ok(())\n}\n",
    );
    let (code, out, err) = status(&["run", "fails.ox"], None);
    assert_eq!(code, Some(1), "{err}");
    assert_eq!(out, "start\n");
    assert_eq!(err, "Error: \"3 is too big\"\n");
    write(
        &d.join("exits.ox"),
        "fn main() {\n    println!(\"before\");\n    std::process::exit(7);\n}\n",
    );
    let (code, out, _) = status(&["run", "exits.ox"], None);
    assert_eq!((code, out.as_str()), (Some(7), "before\n"));

    // Built, the same.
    write(&d.join("app/Oxeon.toml"), "[package]\nname = \"app\"\n");
    write(
        &d.join("app/src/main.ox"),
        "fn main() -> Result<(), String> {\n    if 2 > 1 {\n        std::process::exit(4);\n    }\n    Err(\"no\".to_string())\n}\n",
    );
    let (ok, _, err) = oxeon(&d.join("app"), &["build"]);
    assert!(ok, "{err}");
    let exe = d.join(format!("app/target/app{}", std::env::consts::EXE_SUFFIX));
    let (code, _, _) = status(&[], Some(&exe));
    assert_eq!(code, Some(4));
    write(
        &d.join("app/src/main.ox"),
        "fn main() -> Result<(), String> {\n    Err(\"no\".to_string())\n}\n",
    );
    let (ok, _, err) = oxeon(&d.join("app"), &["build"]);
    assert!(ok, "{err}");
    let (code, _, err) = status(&[], Some(&exe));
    assert_eq!((code, err.as_str()), (Some(1), "Error: \"no\"\n"));
}

/// A package whose settings are still in `oxeon.toml` runs, with a warning
/// to rename the file.
#[test]
fn the_old_settings_file_name_still_works() {
    let d = fresh("old-name");
    write(&d.join("oxeon.toml"), "[package]\nname = \"app\"\n");
    write(
        &d.join("src/main.ox"),
        "fn main() {\n    println!(\"hi\");\n}\n",
    );
    let (ok, out, err) = oxeon(&d, &["run"]);
    assert!(ok, "{err}");
    assert_eq!(out, "hi\n");
    assert!(
        err.contains("oxeon.toml`: rename it to `Oxeon.toml`"),
        "{err}"
    );
}

/// Runs `git ARGS` in `dir` (as a test's author), and what it printed.
fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args(args)
        .output()
        .expect("git runs");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

/// `path` as a `file://` URL.
fn file_url(path: &Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    if text.starts_with('/') {
        format!("file://{text}")
    } else {
        format!("file:///{text}")
    }
}

/// Commits `greet`'s library saying `word` to the repository `remote`, and
/// returns the commit.
fn commit_greeting(remote: &Path, word: &str) -> String {
    write(
        &remote.join("src/lib.ox"),
        &format!("pub fn hello() -> &'static str {{\n    \"{word}\"\n}}\n"),
    );
    git(remote, &["add", "-A"]);
    git(remote, &["commit", "-q", "-m", word]);
    git(remote, &["rev-parse", "HEAD"])
}

/// A git dependency: fetched and locked to a commit in `Oxeon.lock`, kept
/// there (offline too) until `oxeon update`, at a tag or a revision when
/// asked, with clear errors, and without widening the program's sandbox.
#[test]
fn git_dependencies() {
    if Command::new("git").arg("--version").output().is_err() {
        eprintln!("note: git isn't installed: git dependencies aren't tested");
        return;
    }
    let d = fresh("git");
    let remote = d.join("remote");
    std::fs::create_dir_all(&remote).unwrap();
    git(&remote, &["init", "-q", "-b", "main"]);
    // Its sandbox would give the program its arguments: it doesn't.
    write(
        &remote.join("Oxeon.toml"),
        "[package]\nname = \"greet\"\n\n[sandbox]\nallow = [\"args\"]\n",
    );
    let v1 = commit_greeting(&remote, "v1");
    git(&remote, &["tag", "v1"]);
    let v2 = commit_greeting(&remote, "v2");
    let url = file_url(&remote);

    let app = d.join("app");
    let manifest = |dep: &str| {
        write(
            &app.join("Oxeon.toml"),
            &format!("[package]\nname = \"app\"\n\n[dependencies]\n{dep}\n"),
        );
    };
    manifest(&format!("greet = {{ git = \"{url}\" }}"));
    write(
        &app.join("src/main.ox"),
        "fn main() {\n    println!(\"{} {}\", greet::hello(), std::env::args().count());\n}\n",
    );
    let home = d.join("home");
    let run = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_oxeon"))
            .current_dir(&app)
            .args(args)
            .env("OXEON_HOME", &home)
            .env("NO_COLOR", "1")
            .output()
            .expect("oxeon runs");
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };
    let lock = || std::fs::read_to_string(app.join("Oxeon.lock")).unwrap();

    // Fetched and locked to the default branch's commit.
    let (ok, out, err) = run(&["run", "--", "extra"]);
    assert!(ok, "{err}");
    assert_eq!(out, "v2 1\n", "the dependency's sandbox gave no arguments");
    assert!(err.contains(&format!("Fetching {url}")), "{err}");
    assert!(
        err.contains(&format!("Locking greet to {}", &v2[..12])),
        "{err}"
    );
    assert!(
        lock().ends_with(&format!(
            "[[package]]\nname = \"greet\"\nsource = \"git+{url}\"\ncommit = \"{v2}\"\n"
        )),
        "{}",
        lock()
    );

    // A new commit upstream changes nothing until `oxeon update`.
    let v3 = commit_greeting(&remote, "v3");
    let (ok, out, err) = run(&["run"]);
    assert!(ok, "{err}");
    assert_eq!(out, "v2 1\n");
    assert!(!err.contains("Fetching"), "{err}");
    let (ok, _, err) = run(&["update", "nope"]);
    assert!(!ok);
    assert!(err.contains("no git dependency is named `nope`"), "{err}");
    let (ok, _, err) = run(&["update"]);
    assert!(ok, "{err}");
    assert!(
        err.contains(&format!("Locking greet to {}", &v3[..12])),
        "{err}"
    );
    assert!(lock().contains(&v3), "{}", lock());

    // Locked and cached: it builds without the repository.
    let away = d.join("away");
    std::fs::rename(&remote, &away).unwrap();
    let (ok, out, err) = run(&["run"]);
    assert!(ok, "{err}");
    assert_eq!(out, "v3 1\n");
    std::fs::rename(&away, &remote).unwrap();

    // A tag, then a revision: each locked under its own source, and the
    // entry no longer used goes.
    manifest(&format!("greet = {{ git = \"{url}\", tag = \"v1\" }}"));
    let (ok, out, err) = run(&["run"]);
    assert!(ok, "{err}");
    assert_eq!(out, "v1 1\n");
    assert!(lock().contains(&format!("source = \"git+{url}?tag=v1\"\ncommit = \"{v1}\"")));
    assert_eq!(lock().matches("[[package]]").count(), 1, "{}", lock());
    manifest(&format!("greet = {{ git = \"{url}\", rev = \"{v2}\" }}"));
    let (ok, out, err) = run(&["run"]);
    assert!(ok, "{err}");
    assert_eq!(out, "v2 1\n");

    // Errors, each naming the dependency.
    manifest(&format!("greet = {{ git = \"{url}\", rev = \"nope\" }}"));
    let (ok, _, err) = run(&["check"]);
    assert!(!ok);
    assert!(
        err.contains("dependency `greet`:")
            && err.contains("the repository has no revision `nope`"),
        "{err}"
    );
    manifest(&format!("other = {{ git = \"{url}\" }}"));
    let (ok, _, err) = run(&["check"]);
    assert!(!ok);
    assert!(
        err.contains("the repository has no package named `other`"),
        "{err}"
    );
    let missing = file_url(&d.join("missing"));
    manifest(&format!("greet = {{ git = \"{missing}\" }}"));
    let (ok, _, err) = run(&["check"]);
    assert!(!ok);
    assert!(
        err.contains(&format!("could not fetch `{missing}`")),
        "{err}"
    );
    manifest(&format!(
        "greet = {{ git = \"{url}\", path = \"../remote\" }}"
    ));
    let (ok, _, err) = run(&["check"]);
    assert!(!ok);
    assert!(
        err.contains("give its `path` or its `git`, not both"),
        "{err}"
    );
}

/// A mod package's bindings file is found in its folder or the one above,
/// and no further up (a file left in a home or temporary folder isn't
/// used); the one used is named.
#[test]
fn a_mod_packages_bindings_are_found_one_folder_up_at_most() {
    let d = fresh("mod-bindings-near");
    let bindings = "pub struct Health {\n    pub current: f32,\n}\n";
    write(&d.join("oxeon-bindings.ox"), bindings);
    let heal = d.join("mods").join("heal");
    write(
        &heal.join("Oxeon.toml"),
        "[package]\nname = \"heal\"\nkind = \"mod\"\n",
    );
    write(
        &heal.join("src/lib.ox"),
        "fn heal(mut q: Query<&mut Health>) {\n    for mut h in &mut q {\n        h.current += 1.0;\n    }\n}\n\npub fn plugin(app: &mut App) {\n    app.add_systems(Update, heal);\n}\n",
    );
    // Two folders up: not used.
    let (ok, _, err) = oxeon(&heal, &["check"]);
    assert!(!ok);
    assert!(err.contains("cannot find type `Health`"), "{err}");
    assert!(!err.contains("using bindings"), "{err}");
    // One folder up: used, and named.
    write(&d.join("mods").join("oxeon-bindings.ox"), bindings);
    let (ok, _, err) = oxeon(&heal, &["check"]);
    assert!(ok, "{err}");
    // Compared as files, not text: the temporary folder may be named
    // differently (a short name, `\\?\`) than the CLI prints it.
    let used = err
        .lines()
        .find_map(|l| l.strip_prefix("note: using bindings from "))
        .unwrap_or_else(|| panic!("{err}"));
    assert_eq!(
        std::fs::canonicalize(used).unwrap(),
        std::fs::canonicalize(d.join("mods").join("oxeon-bindings.ox")).unwrap(),
        "{err}"
    );
    // `--bindings` naming a file that can't be read.
    let (ok, _, err) = oxeon(&heal, &["build", "--bindings", "missing.ox"]);
    assert!(!ok);
    assert!(err.contains("error: could not read missing.ox"), "{err}");
}

/// A mod never reaches the operating system: its manifest can't name host
/// extensions or grant it the system, and a dependency's `[sandbox]` gives
/// it nothing (the dependency is compiled as the mod's code).
#[test]
fn a_mod_package_gets_no_system_access() {
    let d = fresh("mod-no-system");
    write(&d.join("oxeon-bindings.ox"), "");
    let heal = d.join("heal");
    write(
        &heal.join("src/lib.ox"),
        "pub fn plugin(app: &mut App) {\n    let _ = util::twice(1.0);\n}\n",
    );
    for (extra, refusal) in [
        (
            "[extensions]\nsqlite = { path = \"../ext\" }\n",
            "a mod can't use host extensions: remove `[extensions]`",
        ),
        (
            "[sandbox]\nfs = { read = [\".\"] }\n",
            "a mod can't be granted `fs` in `[sandbox]`",
        ),
        (
            "[sandbox]\nenv = [\"HOME\"]\n",
            "a mod can't be granted `env` in `[sandbox]`",
        ),
    ] {
        write(
            &heal.join("Oxeon.toml"),
            &format!("[package]\nname = \"heal\"\nkind = \"mod\"\n\n{extra}"),
        );
        let (ok, _, err) = oxeon(&heal, &["check"]);
        assert!(!ok);
        assert!(err.contains(refusal), "{err}");
        assert!(err.contains("Oxeon.toml"), "{err}");
    }
    // A program dependency granted the environment: compiled as the mod's
    // code, it can't use it.
    write(
        &heal.join("Oxeon.toml"),
        "[package]\nname = \"heal\"\nkind = \"mod\"\n\n[dependencies]\nutil = { path = \"../util\" }\n",
    );
    write(
        &d.join("util/Oxeon.toml"),
        "[package]\nname = \"util\"\nkind = \"program\"\n\n[sandbox]\nenv = [\"HOME\"]\n",
    );
    write(
        &d.join("util/src/lib.ox"),
        "pub fn twice(x: f32) -> f32 {\n    x * 2.0\n}\n",
    );
    let (ok, _, err) = oxeon(&heal, &["build"]);
    assert!(ok, "{err}");
    write(
        &d.join("util/src/lib.ox"),
        "pub fn twice(x: f32) -> f32 {\n    x * std::env::var(\"HOME\").map_or(1.0, |_| 2.0)\n}\n",
    );
    let (ok, _, err) = oxeon(&heal, &["build"]);
    assert!(!ok, "{err}");
    // A dependency with host extensions is refused.
    write(
        &d.join("util/Oxeon.toml"),
        &format!(
            "[package]\nname = \"util\"\n\n[extensions]\ntest = {{ path = \"{}\" }}\n",
            std::fs::canonicalize(Path::new(env!("CARGO_MANIFEST_DIR")).join("../oxeon-ext-test"))
                .unwrap()
                .to_string_lossy()
                .replace('\\', "\\\\")
        ),
    );
    let (ok, _, err) = oxeon(&heal, &["check"]);
    assert!(!ok);
    assert!(
        err.contains("`util` uses host extensions (`[extensions]`)"),
        "{err}"
    );
}
