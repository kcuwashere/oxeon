//! The template mods, run headless in the game's mod API: each compiles
//! against the game's bindings, and does what it says.

use std::time::Duration;

use bevy::prelude::*;
use bevy::time::TimeUpdateStrategy;
use oxeon::{LoadModSource, ModReport};
use oxeon_playground::{Hud, Keys, ModApi, Shape};

fn game() -> App {
    let mut app = App::new();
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
                ModReport::Loaded { .. } => loaded = true,
                other => panic!("{name}: {other:?}"),
            }
        }
    }
    assert!(loaded, "{name} didn't load");
}

fn shapes(app: &mut App) -> Vec<(Transform, Shape)> {
    let mut q = app.world_mut().query::<(&Transform, &Shape)>();
    q.iter(app.world()).map(|(t, s)| (*t, *s)).collect()
}

#[test]
fn orbit_circles_twelve_shapes() {
    let mut app = game();
    run(&mut app, "orbit.ox", 30);
    let first = shapes(&mut app);
    assert_eq!(first.len(), 12);
    assert!(first.iter().all(|(_, s)| s.kind == 0));
    // They move, at a radius between 120 and 200.
    app.update();
    let second = shapes(&mut app);
    for (t, _) in &second {
        let r = t.translation.truncate().length();
        assert!((119.0..=201.0).contains(&r), "radius {r}");
    }
    assert_ne!(first[0].0.translation, second[0].0.translation);
}

#[test]
fn the_ship_turns_moves_and_fires() {
    let mut app = game();
    run(&mut app, "ship.ox", 5);
    assert_eq!(shapes(&mut app).len(), 1);
    *app.world_mut().resource_mut::<Keys>() = Keys {
        up: true,
        left: true,
        space: true,
        ..Default::default()
    };
    for _ in 0..20 {
        app.update();
    }
    let all = shapes(&mut app);
    let ship = all.iter().find(|(_, s)| s.kind == 2).unwrap().0;
    assert!(ship.translation.length() > 10.0, "{ship:?}");
    assert!(ship.rotation.z.abs() > 0.1, "it turned: {ship:?}");
    let bullets = all.iter().filter(|(_, s)| s.kind == 0).count();
    assert!(bullets >= 2, "{bullets} bullets");
    // Bullets disappear after their life (1.2 s).
    app.world_mut().resource_mut::<Keys>().space = false;
    for _ in 0..90 {
        app.update();
    }
    assert_eq!(
        shapes(&mut app).iter().filter(|(_, s)| s.kind == 0).count(),
        0
    );
}

#[test]
fn rain_falls_and_counts_lives() {
    let mut app = game();
    run(&mut app, "rain.ox", 5);
    assert_eq!(app.world().resource::<Hud>().lives, 5);
    // Nobody catches anything (the mouse is far away): the squares fall
    // past the bottom.
    app.world_mut().resource_mut::<Keys>().mouse_x = 10_000.0;
    for _ in 0..400 {
        app.update();
    }
    let hud = app.world().resource::<Hud>();
    assert!(hud.lives < 5, "{hud:?}");
    assert_eq!(hud.score, 0);
}

#[test]
fn breakout_serves_and_breaks_bricks() {
    let mut app = game();
    run(&mut app, "breakout.ox", 5);
    let bricks = |app: &mut App| {
        shapes(app)
            .iter()
            .filter(|(t, s)| s.kind == 1 && t.scale.y > 20.0)
            .count()
    };
    assert_eq!(bricks(&mut app), 50);
    assert_eq!(app.world().resource::<Hud>().lives, 3);
    // Serve straight up from the middle: the ball reaches the wall.
    app.world_mut().resource_mut::<Keys>().space = true;
    app.update();
    app.world_mut().resource_mut::<Keys>().space = false;
    for _ in 0..240 {
        app.update();
    }
    assert!(bricks(&mut app) < 50, "no brick broke");
    assert!(app.world().resource::<Hud>().score > 0);
}
