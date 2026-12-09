//! The template mods, run headless in the game's mod API: each compiles
//! against the game's bindings, and does what it says.

use std::time::Duration;

use bevy::prelude::*;
use bevy::time::TimeUpdateStrategy;
use oxeon::{LoadModSource, ModReport};
use oxeon_playground::ModApi;
use oxeon_playground::api::{Draw, KEYS, Keyboard, Mouse, Number};

fn game() -> App {
    let mut app = App::new();
    oxeon_playground::skins::add_assets(&mut app);
    app.add_plugins((MinimalPlugins, AssetPlugin::default(), ModApi))
        .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(
            16,
        )));
    app.finish();
    app.cleanup();
    app
}

fn template(name: &str) -> String {
    std::fs::read_to_string(format!(
        "{}/../templates/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap()
}

/// Loads a template and runs `frames` frames; panics unless it loaded.
fn run(app: &mut App, name: &str, frames: usize) {
    app.world_mut().write_message(LoadModSource {
        name: name.to_owned(),
        source: template(name),
    });
    let mut loaded = false;
    for _ in 0..frames {
        app.update();
        for report in app
            .world_mut()
            .resource_mut::<bevy::ecs::message::Messages<ModReport>>()
            .drain()
        {
            match report {
                ModReport::Loaded { notes, .. } => {
                    // Every function of a template compiles.
                    assert!(notes.is_empty(), "{name}:\n{}", notes.join("\n"));
                    loaded = true
                }
                other => panic!("{name}: {other:?}"),
            }
        }
    }
    assert!(loaded, "{name} didn't load");
}

/// Runs `frames` frames; panics if a mod stops.
fn step(app: &mut App, frames: usize) {
    for _ in 0..frames {
        app.update();
        for report in app
            .world_mut()
            .resource_mut::<bevy::ecs::message::Messages<ModReport>>()
            .drain()
        {
            assert!(matches!(report, ModReport::Loaded { .. }), "{report:?}");
        }
    }
}

fn draws(app: &mut App) -> Vec<(Transform, Draw)> {
    let mut q = app.world_mut().query::<(&Transform, &Draw)>();
    q.iter(app.world()).map(|(t, d)| (*t, *d)).collect()
}

fn numbers(app: &mut App) -> Vec<f32> {
    let mut q = app.world_mut().query::<&Number>();
    let mut v: Vec<f32> = q.iter(app.world()).map(|n| n.value).collect();
    v.sort_by(f32::total_cmp);
    v
}

/// Holds these keys (by `Key` name) this frame, as just pressed.
fn press(app: &mut App, keys: &[&str]) {
    let bits = keys.iter().fold(0u64, |acc, name| {
        acc | 1 << KEYS.iter().position(|(_, n)| n == name).expect("a key")
    });
    *app.world_mut().resource_mut::<Keyboard>() = Keyboard {
        held: bits,
        pressed: bits,
        released: 0,
    };
}

/// Keeps holding these keys, no longer just pressed.
fn hold(app: &mut App, keys: &[&str]) {
    press(app, keys);
    app.world_mut().resource_mut::<Keyboard>().pressed = 0;
}

#[test]
fn orbit_circles_the_mouse() {
    let mut app = game();
    run(&mut app, "orbit.ox", 5);
    let before = draws(&mut app);
    assert_eq!(before.len(), 12);
    step(&mut app, 30);
    let after = draws(&mut app);
    assert!(
        before
            .iter()
            .zip(&after)
            .any(|(a, b)| a.0.translation != b.0.translation)
    );
    // A click adds a circle; C clears them all.
    app.world_mut().resource_mut::<Mouse>().pressed = 1;
    step(&mut app, 1);
    app.world_mut().resource_mut::<Mouse>().pressed = 0;
    step(&mut app, 1);
    assert_eq!(draws(&mut app).len(), 13);
    press(&mut app, &["C"]);
    step(&mut app, 2);
    assert_eq!(draws(&mut app).len(), 0);
}

#[test]
fn the_ship_flies_fires_and_meets_rocks() {
    let mut app = game();
    run(&mut app, "ship.ox", 5);
    let ship = |app: &mut App| {
        draws(app)
            .into_iter()
            .find(|(_, d)| d.kind == 2)
            .expect("the ship")
            .0
    };
    let start = ship(&mut app);
    hold(&mut app, &["Right", "Up"]);
    step(&mut app, 20);
    let moved = ship(&mut app);
    assert_ne!(moved.rotation, start.rotation, "turns");
    assert_ne!(moved.translation, start.translation, "flies");
    hold(&mut app, &["Space"]);
    step(&mut app, 3);
    assert!(
        draws(&mut app)
            .iter()
            .any(|(_, d)| d.kind == 0 && d.width == 6.0),
        "fires"
    );
    hold(&mut app, &[]);
    // The first wave of rocks.
    step(&mut app, 60);
    let all: Vec<(u32, f32)> = draws(&mut app)
        .iter()
        .map(|(_, d)| (d.kind, d.width))
        .collect();
    assert!(
        draws(&mut app)
            .iter()
            .any(|(_, d)| d.kind == 1 && d.width == 64.0),
        "rocks: {all:?}"
    );
    step(&mut app, 300);
}

#[test]
fn rain_falls_and_counts_lives() {
    let mut app = game();
    run(&mut app, "rain.ox", 5);
    assert_eq!(numbers(&mut app), [0.0, 5.0]);
    // Nobody catches anything: the mouse holds the bucket in a corner.
    app.world_mut().resource_mut::<Mouse>().x = -10_000.0;
    step(&mut app, 600);
    let n = numbers(&mut app);
    assert!(n.contains(&0.0) || n[1] < 5.0, "{n:?}");
    assert!(
        n.iter().any(|v| *v < 5.0 && *v != 0.0) || n == [0.0, 0.0],
        "lives went down: {n:?}"
    );
}

#[test]
fn breakout_serves_and_breaks_bricks() {
    let mut app = game();
    run(&mut app, "breakout.ox", 5);
    let bricks = |app: &mut App| {
        draws(app)
            .iter()
            .filter(|(_, d)| d.kind == 1 && d.height == 20.0)
            .count()
    };
    assert_eq!(bricks(&mut app), 60);
    assert_eq!(numbers(&mut app), [0.0, 3.0]);
    // The paddle (110 wide, 14 high) follows the arrow keys.
    let paddle_x = |app: &mut App| {
        draws(app)
            .iter()
            .find(|(_, d)| d.width == 110.0 && d.height == 14.0)
            .map(|(t, _)| t.translation.x)
            .expect("a paddle")
    };
    let start = paddle_x(&mut app);
    hold(&mut app, &["Right"]);
    step(&mut app, 10);
    assert!(
        paddle_x(&mut app) > start + 10.0,
        "the paddle didn't move right"
    );
    hold(&mut app, &["Left"]);
    step(&mut app, 20);
    assert!(
        paddle_x(&mut app) < start - 10.0,
        "the paddle didn't move left"
    );
    hold(&mut app, &[]);
    // Serve straight up from the middle: the ball reaches the wall.
    press(&mut app, &["Space"]);
    step(&mut app, 1);
    hold(&mut app, &[]);
    step(&mut app, 240);
    assert!(bricks(&mut app) < 60, "no brick broke");
    assert_ne!(numbers(&mut app), [0.0, 3.0], "no points");
}

/// The game lends mods `Hills::height`; the ball rolls downhill with it.
#[test]
fn hills_ball_rolls_downhill_with_the_games_method() {
    let mut app = game();
    run(&mut app, "hills.ox", 3);
    let ball = |app: &mut App| {
        draws(app)
            .into_iter()
            .find(|(_, d)| d.width == 22.0)
            .expect("the ball")
            .0
            .translation
    };
    let hills = oxeon_playground::Hills::default();
    // The land under the ball falls as it rolls.
    let start = ball(&mut app);
    step(&mut app, 120);
    let end = ball(&mut app);
    assert_ne!(start, end, "rolls");
    assert!(hills.height(end.x, end.y) < hills.height(start.x, start.y));
    // A click drops it at the mouse.
    app.world_mut().resource_mut::<Mouse>().x = 200.0;
    app.world_mut().resource_mut::<Mouse>().y = 100.0;
    app.world_mut().resource_mut::<Mouse>().pressed = 1;
    step(&mut app, 1);
    let dropped = ball(&mut app);
    assert!((dropped.x - 200.0).abs() < 5.0 && (dropped.y - 100.0).abs() < 5.0);
}

/// A `u8` charge panics on the sixth press: the mod stops, with the
/// overflow as the reason.
#[test]
fn overflow_panics_on_the_sixth_press() {
    let mut app = game();
    run(&mut app, "overflow.ox", 3);
    for _ in 0..5 {
        press(&mut app, &["Space"]);
        step(&mut app, 1);
        hold(&mut app, &[]);
        step(&mut app, 1);
    }
    assert_eq!(numbers(&mut app), [250.0]);
    press(&mut app, &["Space"]);
    app.update();
    let reports: Vec<ModReport> = app
        .world_mut()
        .resource_mut::<bevy::ecs::message::Messages<ModReport>>()
        .drain()
        .collect();
    let text = format!("{reports:?}");
    assert!(
        matches!(reports.as_slice(), [ModReport::Failed { .. }]) && text.contains("overflow"),
        "{text}"
    );
}

/// The general API: shapes and numbers, keyboard and mouse queries, the
/// camera, outlines and sounds, through the game's Oxeon code.
#[test]
fn the_game_api_works_from_mods() {
    use oxeon_playground::api::{Line, Sound, View};
    let mut app = game();
    app.world_mut().write_message(LoadModSource {
        name: "api.ox".to_owned(),
        source: r#"
            #[derive(Component)]
            struct Player;

            fn setup(mut commands: Commands, mut view: ResMut<View>, mut background: ResMut<Background>) {
                commands.spawn((Transform::from_xyz(0.0, 0.0, 0.0), Draw::circle(30.0).color(1.0, 0.5, 0.0).alpha(0.5), Player));
                commands.spawn((Transform::from_xyz(0.0, 100.0, 0.0), Number::new(7.0).size(48.0).decimals(1)));
                view.zoom = 2.0;
                background.r = 0.2;
            }

            fn play(
                keyboard: Res<Keyboard>,
                mouse: Res<Mouse>,
                mut players: Query<&mut Transform, With<Player>>,
                mut lines: MessageWriter<Line>,
                mut sounds: MessageWriter<Sound>,
            ) {
                for mut t in &mut players {
                    t.translation.x += keyboard.horizontal() * 10.0;
                    if keyboard.just_pressed(Key::Space) || mouse.just_pressed(MouseButton::Left) {
                        sounds.write(Sound::tone(440.0, 0.1).wave(Wave::Square).slide_to(880.0));
                    }
                    lines.write(Line::new(t.translation.truncate(), mouse.position()).color(0.0, 1.0, 0.0));
                }
            }

            pub fn plugin(app: &mut App) {
                app.add_systems(Startup, setup);
                app.add_systems(Update, play);
            }
        "#
        .to_owned(),
    });
    for _ in 0..3 {
        app.update();
        for report in app
            .world_mut()
            .resource_mut::<bevy::ecs::message::Messages<ModReport>>()
            .drain()
        {
            assert!(matches!(report, ModReport::Loaded { .. }), "{report:?}");
        }
    }
    let draw = *app
        .world_mut()
        .query::<&Draw>()
        .single(app.world())
        .unwrap();
    assert_eq!((draw.kind, draw.width, draw.r, draw.a), (0, 30.0, 1.0, 0.5));
    let number = *app
        .world_mut()
        .query::<&Number>()
        .single(app.world())
        .unwrap();
    assert_eq!((number.value, number.size, number.decimals), (7.0, 48.0, 1));
    assert_eq!(app.world().resource::<View>().zoom, 2.0);
    // Hold the right arrow and press space.
    let bit = |name: &str| 1u64 << KEYS.iter().position(|(_, n)| *n == name).unwrap();
    *app.world_mut().resource_mut::<Keyboard>() = Keyboard {
        held: bit("Right") | bit("Space"),
        pressed: bit("Space"),
        released: 0,
    };
    app.update();
    let x = app
        .world_mut()
        .query_filtered::<&Transform, With<Draw>>()
        .single(app.world())
        .unwrap()
        .translation
        .x;
    assert_eq!(x, 10.0);
    let sounds: Vec<Sound> = app
        .world_mut()
        .resource_mut::<bevy::ecs::message::Messages<Sound>>()
        .drain()
        .collect();
    assert_eq!(sounds.len(), 1);
    assert_eq!(
        (sounds[0].frequency, sounds[0].wave, sounds[0].slide_to),
        (440.0, 1, 880.0)
    );
    let lines = app
        .world_mut()
        .resource_mut::<bevy::ecs::message::Messages<Line>>()
        .drain()
        .count();
    assert!(lines >= 1);
}

/// The page's empty mod (in `main.js`) compiles and moves with the keys.
#[test]
fn the_new_mod_starter_works() {
    let page =
        std::fs::read_to_string(format!("{}/../web/src/main.js", env!("CARGO_MANIFEST_DIR")))
            .unwrap();
    let start = page.find("const NEW_MOD = `").unwrap() + "const NEW_MOD = `".len();
    let source = &page[start..start + page[start..].find("`;").unwrap()];
    let mut app = game();
    app.world_mut().write_message(LoadModSource {
        name: "mod.ox".to_owned(),
        source: source.to_owned(),
    });
    step(&mut app, 3);
    hold(&mut app, &["Right"]);
    step(&mut app, 10);
    assert!(draws(&mut app)[0].0.translation.x > 0.0);
}

/// Stack, in 3D: dropping the slider over the tower adds a block.
#[test]
fn stack_drops_blocks_onto_the_tower() {
    use oxeon_playground::api::{Draw3d, View3d};
    let mut app = game();
    run(&mut app, "stack.ox", 3);
    assert!(app.world().resource::<View3d>().on, "the 3D view is on");
    let solids = |app: &mut App| app.world_mut().query::<&Draw3d>().iter(app.world()).count();
    // The base and the slider.
    assert_eq!(solids(&mut app), 2);
    // The slider starts at one end and crosses the middle after about 1.5 s.
    step(&mut app, 92);
    press(&mut app, &["Space"]);
    step(&mut app, 1);
    hold(&mut app, &[]);
    step(&mut app, 2);
    // The base, the placed block, maybe a cut-off piece, and a new slider.
    assert!(solids(&mut app) >= 3, "{}", solids(&mut app));
    assert_eq!(numbers(&mut app), [1.0]);
}

/// `keys.ox` is what `key_enum` generates from the game's keys: regenerate
/// it with `OXEON_WRITE_KEYS=1 cargo test` after changing `KEYS`.
#[test]
fn keys_ox_matches_the_games_keys() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/src/keys.ox");
    let generated = oxeon_playground::api::key_enum();
    if std::env::var("OXEON_WRITE_KEYS").is_ok() {
        std::fs::write(path, &generated).unwrap();
    }
    assert_eq!(
        std::fs::read_to_string(path).unwrap_or_default(),
        generated,
        "run with OXEON_WRITE_KEYS=1"
    );
}

/// The wardrobe loads the game's tints by name, the game paints the squares
/// with them, and Space passes the handles along.
#[test]
fn wardrobe_loads_tints_and_swaps_handles() {
    use oxeon_playground::skins::{TINTS, Tint};
    let mut app = game();
    run(&mut app, "wardrobe.ox", 5);
    // The tints load off the main thread: give them frames.
    let colors = |app: &mut App| -> Vec<(f32, [f32; 3])> {
        let mut q = app.world_mut().query::<(&Transform, &Draw)>();
        let mut v: Vec<_> = q
            .iter(app.world())
            .map(|(t, d)| (t.translation.x, [d.r, d.g, d.b]))
            .collect();
        v.sort_by(|a, b| a.0.total_cmp(&b.0));
        v
    };
    let tint = |name: &str| -> [f32; 3] {
        let text = TINTS.iter().find(|t| t.0 == name).unwrap().1;
        let n: Vec<f32> = text.split(' ').map(|x| x.parse().unwrap()).collect();
        [n[0], n[1], n[2]]
    };
    let names = [
        "red.tint",
        "gold.tint",
        "green.tint",
        "blue.tint",
        "violet.tint",
    ];
    let mut loaded = false;
    for _ in 0..200 {
        step(&mut app, 1);
        if colors(&mut app)
            .iter()
            .map(|c| c.1)
            .eq(names.iter().map(|n| tint(n)))
        {
            loaded = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        loaded,
        "the squares take the tints' colors: {:?}",
        colors(&mut app)
    );
    assert_eq!(app.world().resource::<Assets<Tint>>().len(), 5);
    // Space: each square takes its neighbor's handle (the same asset).
    press(&mut app, &["Space"]);
    step(&mut app, 1);
    hold(&mut app, &[]);
    step(&mut app, 3);
    let swapped: Vec<[f32; 3]> = colors(&mut app).into_iter().map(|c| c.1).collect();
    let want: Vec<[f32; 3]> = (0..5).map(|i| tint(names[(i + 1) % 5])).collect();
    assert_eq!(swapped, want);
    assert_eq!(app.world().resource::<Assets<Tint>>().len(), 5);
}
