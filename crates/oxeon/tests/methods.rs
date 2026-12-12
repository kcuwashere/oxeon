//! The game's methods on its resources, called by mods (M10's host
//! table): `keys.pressed(KeyCode::ArrowLeft)`.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use bevy_app::{App, TaskPoolPlugin};
use bevy_ecs::prelude::*;
use bevy_input::ButtonInput;
use bevy_input::keyboard::KeyCode;
use bevy_input::mouse::MouseButton;
use bevy_reflect::Reflect;
use bevy_time::{TimePlugin, TimeUpdateStrategy};
use oxeon::prelude::*;

#[derive(Component, Reflect, Default)]
#[reflect(Component)]
struct Player {
    x: i32,
    jumps: u32,
    clicks: u32,
    seen: u32,
}

/// A resource of the game's, with methods that take arguments of each
/// kind.
#[derive(Resource, Reflect, Clone, Default)]
struct Board {
    cells: Vec<u8>,
    width: u32,
}

#[derive(Reflect, Clone, Copy)]
enum Dir {
    Left,
    Right,
}

#[derive(Reflect, Clone)]
struct Spot {
    x: u32,
    y: u32,
}

/// A resource exposed as data, with a method too.
#[derive(Resource, Reflect, Clone, Default)]
#[reflect(Resource, Component)]
struct Score {
    points: u32,
}

/// How many times the game's `Counted` was copied.
static COPIES: AtomicUsize = AtomicUsize::new(0);

#[derive(Resource, Reflect, Default)]
struct Counted {
    n: u32,
}

impl Clone for Counted {
    fn clone(&self) -> Self {
        COPIES.fetch_add(1, Ordering::SeqCst);
        Counted { n: self.n }
    }
}

fn game() -> App {
    let mut app = App::new();
    app.add_plugins((
        TaskPoolPlugin::default(),
        TimePlugin,
        bevy_asset::AssetPlugin::default(),
        OxeonPlugin::default(),
    ))
    .register_type::<KeyCode>()
    .register_type::<MouseButton>()
    .init_resource::<ButtonInput<KeyCode>>()
    .init_resource::<ButtonInput<MouseButton>>()
    .insert_resource(Board {
        cells: (0..12).collect(),
        width: 4,
    })
    .insert_resource(Score { points: 5 })
    .init_resource::<Counted>()
    .expose_to_mods::<Player>()
    .expose_to_mods::<Score>()
    .expose_method_to_mods(
        "pressed",
        &["input"],
        |k: &ButtonInput<KeyCode>, input: KeyCode| k.pressed(input),
    )
    .expose_method_to_mods(
        "just_pressed",
        &["input"],
        |k: &ButtonInput<KeyCode>, input: KeyCode| k.just_pressed(input),
    )
    .expose_method_to_mods(
        "pressed",
        &["input"],
        |m: &ButtonInput<MouseButton>, input: MouseButton| m.pressed(input),
    )
    .expose_method_to_mods("cell", &["x", "y"], |b: &Board, x: u32, y: u32| {
        b.cells
            .get((y * b.width + x) as usize)
            .copied()
            .unwrap_or(255)
    })
    .expose_method_to_mods("len", &[], |b: &Board| b.cells.len() as u32)
    // Indexes as Rust does: panics past the cells.
    .expose_method_to_mods("at", &["i"], |b: &Board, i: u32| b.cells[i as usize])
    .expose_method_to_mods(
        "count",
        &["name", "spot", "dir", "near"],
        |_: &Board, name: String, spot: Spot, dir: Dir, near: Option<Vec<u8>>| {
            let shift = match dir {
                Dir::Left => 0.5,
                Dir::Right => 0.25,
            };
            (name.chars().count() as u32 + spot.x * 10 + spot.y * 100) as f32
                + shift
                + near.map_or(0.0, |v| v.len() as f32 * 1000.0)
        },
    )
    .expose_method_to_mods("doubled", &[], |s: &Score| s.points * 2)
    .expose_method_to_mods("n", &[], |c: &Counted| c.n)
    .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(
        100,
    )));
    app.finish();
    app.cleanup();
    app
}

/// Loads a mod from text; the reports until it loaded or failed.
fn load(app: &mut App, source: &str) -> Vec<ModReport> {
    app.world_mut().write_message(LoadModSource {
        name: "methods.ox".to_owned(),
        source: source.to_owned(),
    });
    let mut seen = Vec::new();
    for _ in 0..5 {
        app.update();
        seen.extend(reports(app));
        if seen.iter().any(|r| {
            matches!(
                r,
                ModReport::Loaded { .. } | ModReport::CompileFailed { .. }
            )
        }) {
            return seen;
        }
    }
    panic!("the mod didn't load: {seen:?}");
}

fn reports(app: &mut App) -> Vec<ModReport> {
    app.world_mut()
        .resource_mut::<bevy_ecs::message::Messages<ModReport>>()
        .drain()
        .collect()
}

fn logs(app: &mut App) -> Vec<String> {
    app.world_mut()
        .resource_mut::<bevy_ecs::message::Messages<ModLog>>()
        .drain()
        .map(|l| l.text)
        .collect()
}

fn player(app: &mut App) -> (i32, u32, u32) {
    let mut q = app.world_mut().query::<&Player>();
    let p = q.single(app.world()).unwrap();
    (p.x, p.jumps, p.clicks)
}

/// A frame's input, as Bevy's input systems leave it: `just_pressed`
/// lasts one frame.
fn frame(app: &mut App, press: &[KeyCode], release: &[KeyCode]) {
    {
        let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
        keys.clear();
        for k in press {
            keys.press(*k);
        }
        for k in release {
            keys.release(*k);
        }
    }
    app.update();
}

const STEER: &str = r#"
fn steer(keys: Res<ButtonInput<KeyCode>>, mouse: Res<ButtonInput<MouseButton>>, mut q: Query<&mut Player>) {
    for mut p in &mut q {
        if keys.pressed(KeyCode::ArrowLeft) {
            p.x -= 1;
        }
        if keys.pressed(KeyCode::ArrowRight) {
            p.x += 1;
        }
        if keys.just_pressed(KeyCode::Space) {
            p.jumps += 1;
        }
        if mouse.pressed(MouseButton::Left) {
            p.clicks += 1;
        }
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Update, steer);
}
"#;

/// A mod reads the keyboard and the mouse through `ButtonInput`'s
/// methods, as a Rust system does; `pressed` on two instances of
/// `ButtonInput` is each one's.
#[test]
fn mods_read_input_through_the_games_methods() {
    let mut app = game();
    app.world_mut().spawn(Player::default());
    load(&mut app, STEER);
    frame(&mut app, &[KeyCode::ArrowLeft, KeyCode::Space], &[]);
    frame(&mut app, &[], &[]);
    frame(&mut app, &[KeyCode::ArrowRight], &[KeyCode::ArrowLeft]);
    app.world_mut()
        .resource_mut::<ButtonInput<MouseButton>>()
        .press(MouseButton::Left);
    frame(&mut app, &[], &[]);
    // Left for two frames, both for none, right for two; one jump; one
    // frame with the mouse down.
    assert_eq!(player(&mut app), (0, 1, 1));
    let failures: Vec<_> = reports(&mut app)
        .into_iter()
        .filter(|r| matches!(r, ModReport::Failed(_)))
        .collect();
    assert!(failures.is_empty(), "{failures:?}");
}

/// Arguments of every kind that crosses (numbers, a `String`, a struct,
/// an enum, an `Option<Vec<u8>>`) reach the game's method, and its
/// results (numbers, `f32`) come back; a method without arguments too.
#[test]
fn arguments_and_results_cross() {
    let mut app = game();
    load(
        &mut app,
        r#"
fn look(board: Res<Board>) {
    info!("{} {} {}", board.cell(1, 2), board.cell(9, 9), board.len());
    let c = board.count(String::from("héllo"), Spot { x: 3, y: 1 }, Dir::Right, None);
    let d = board.count(String::new(), Spot { x: 0, y: 0 }, Dir::Left, Some(vec![1, 2]));
    info!("{c} {d}");
}

pub fn plugin(app: &mut App) {
    app.add_systems(Update, look);
}
"#,
    );
    let mut lines = logs(&mut app);
    app.update();
    lines.extend(logs(&mut app));
    assert_eq!(&lines[..2], ["9 255 12", "135.25 2000.5"], "{lines:?}");
}

/// The game's resource is copied once for its methods, and again only
/// once it changed.
#[test]
fn copies_are_kept_until_the_resource_changes() {
    let mut app = game();
    load(
        &mut app,
        "fn see(c: Res<Counted>) { info!(\"{}\", c.n()); }\n\
         pub fn plugin(app: &mut App) { app.add_systems(Update, see); }",
    );
    for _ in 0..3 {
        app.update();
    }
    let before = COPIES.load(Ordering::SeqCst);
    for _ in 0..3 {
        app.update();
    }
    assert_eq!(
        COPIES.load(Ordering::SeqCst),
        before,
        "unchanged: no copies"
    );
    app.world_mut().resource_mut::<Counted>().n = 7;
    app.update();
    app.update();
    assert_eq!(COPIES.load(Ordering::SeqCst), before + 1);
    assert_eq!(logs(&mut app).last().map(String::as_str), Some("7"));
}

/// A resource exposed as data has its methods too, under `Res`; under
/// `ResMut` (the mod could have changed it first) a call fails, saying to
/// take `Res`.
#[test]
fn methods_of_resources_exposed_as_data() {
    let mut app = game();
    app.insert_resource(ModFailurePolicy::Always(FailureAction::DisableSystem));
    let loaded = load(
        &mut app,
        "fn see(s: Res<Score>) { info!(\"{} {}\", s.points, s.doubled()); }\n\
         fn bump(mut s: ResMut<Score>) { s.points += 1; info!(\"{}\", s.doubled()); }\n\
         pub fn plugin(app: &mut App) { app.add_systems(Update, (see, bump).chain()); }",
    );
    app.update();
    let lines = logs(&mut app);
    assert!(lines.contains(&"5 10".to_owned()), "{lines:?}");
    let failed: Vec<String> = loaded
        .into_iter()
        .chain(reports(&mut app))
        .filter_map(|r| match r {
            ModReport::Failed(f) => Some(f.error),
            _ => None,
        })
        .collect();
    assert!(
        failed
            .iter()
            .any(|e| e.contains("`Score::doubled`") && e.contains("take `Res<Score>`")),
        "{failed:?}"
    );
    // Nothing of the failed call was written.
    assert_eq!(app.world().resource::<Score>().points, 5);
}

/// A method the game doesn't have, or with another signature, fails the
/// mod's load; one called from a system that doesn't take its resource
/// fails the call.
#[test]
fn calls_are_checked() {
    for (source, why) in [
        (
            "fn f(b: Res<Board>) { let x: bool = HostTable.call(\"Board::nope\", &()); }",
            "the game has no method `Board::nope`",
        ),
        (
            "fn f(b: Res<Board>) { let x: bool = HostTable.call(\"Board::len\", &()); }",
            "with another result",
        ),
        (
            "struct A { x: u32 }\nfn f(b: Res<Board>) { let x: u8 = HostTable.call(\"Board::cell\", &A { x: 1 }); }",
            "with other arguments",
        ),
    ] {
        let mut app = game();
        let reports = load(
            &mut app,
            &format!("{source}\npub fn plugin(app: &mut App) {{ app.add_systems(Update, f); }}"),
        );
        assert!(
            reports.iter().any(|r| matches!(r, ModReport::CompileFailed { errors, .. } if errors.iter().any(|e| e.contains(why)))),
            "{source}: {reports:?}"
        );
    }
    let mut app = game();
    app.insert_resource(ModFailurePolicy::Always(FailureAction::DisableSystem));
    let loaded = load(
        &mut app,
        "fn f(mut q: Query<&mut Player>) { let n: u32 = HostTable.call(\"Board::len\", &()); for mut p in &mut q { p.seen = n; } }\n\
         pub fn plugin(app: &mut App) { app.add_systems(Update, f); }",
    );
    app.world_mut().spawn(Player::default());
    app.update();
    let failed: Vec<String> = loaded
        .into_iter()
        .chain(reports(&mut app))
        .filter_map(|r| match r {
            ModReport::Failed(f) => Some(f.error),
            _ => None,
        })
        .collect();
    assert!(
        failed
            .iter()
            .any(|e| e.contains("doesn't take `Res<Board>`")),
        "{failed:?}"
    );
}

/// A game's method that panics on what the mod passed (an index past the
/// end) fails the mod's call, reported, instead of taking the game down;
/// the game goes on.
#[test]
fn a_panicking_method_fails_the_call() {
    let mut app = game();
    app.insert_resource(ModFailurePolicy::Always(FailureAction::DisableSystem));
    let loaded = load(
        &mut app,
        "fn f(b: Res<Board>, mut q: Query<&mut Player>) { let n = b.at(1000); for mut p in &mut q { p.seen = n as u32; } }\n\
         pub fn plugin(app: &mut App) { app.add_systems(Update, f); }",
    );
    app.world_mut().spawn(Player::default());
    app.update();
    app.update();
    let failed: Vec<String> = loaded
        .into_iter()
        .chain(reports(&mut app))
        .filter_map(|r| match r {
            ModReport::Failed(f) => Some(f.error),
            _ => None,
        })
        .collect();
    assert_eq!(failed.len(), 1, "{failed:?}");
    assert!(
        failed[0].contains("`Board::at` panicked") && failed[0].contains("index out of bounds"),
        "{failed:?}"
    );
    let mut q = app.world_mut().query::<&Player>();
    assert_eq!(q.single(app.world()).unwrap().seen, 0);
}

/// The bindings declare each resource with methods, the types their
/// arguments use, and the methods.
#[test]
fn bindings_declare_methods() {
    let app = game();
    let text = &app.world().resource::<oxeon::OxeonBindings>().declarations;
    for expected in [
        "pub struct ButtonInput<T>(core::marker::PhantomData<T>);",
        "impl ButtonInput<KeyCode> {\n    /// The game's `ButtonInput<KeyCode>::pressed`.\n    pub fn pressed(&self, input: KeyCode) -> bool {\n        HostTable.call(\"ButtonInput<KeyCode>::pressed\", &ButtonInputKeyCodePressedArgs { input })\n    }\n",
        "impl ButtonInput<MouseButton> {",
        "pub enum KeyCode {",
        "    ArrowLeft,\n",
        "pub fn cell(&self, x: u32, y: u32) -> u8 {",
        "pub fn len(&self) -> u32 {\n        HostTable.call(\"Board::len\", &())\n    }",
        "pub fn count(&self, name: String, spot: Spot, dir: Dir, near: Option<Vec<u8>>) -> f32 {",
        "pub struct Board { unused: u8 }",
        "impl Score {",
    ] {
        assert!(text.contains(expected), "{expected}\n---\n{text}");
    }
    // Declared once.
    assert_eq!(text.matches("pub struct ButtonInput<").count(), 1, "{text}");
}
