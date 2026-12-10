//! Host events and callbacks: the game triggers an event (Bevy's
//! `commands.trigger`), and a mod's observer (`app.add_observer(..)`, a
//! function taking `On<E>`) runs then, as a Rust observer would.

use std::time::Duration;

use bevy_app::{App, TaskPoolPlugin, Update};
use bevy_ecs::prelude::*;
use bevy_reflect::Reflect;
use bevy_time::{TimePlugin, TimeUpdateStrategy};
use oxeon::prelude::*;

#[derive(Component, Reflect, Default)]
#[reflect(Component)]
struct Health {
    hp: f32,
    hits: u32,
}

/// What the game reports: plain data, which a mod gets as it would a
/// message.
#[derive(Event, Reflect, Clone)]
struct Damage {
    amount: f32,
    from: String,
}

/// A resource mods see as data.
#[derive(Resource, Reflect, Default)]
#[reflect(Resource, Component)]
struct Tally {
    n: u32,
}

/// Seen by the game's system that runs after the trigger, in the same
/// frame: the observer has run by then.
#[derive(Resource, Default)]
struct SeenAfter(Vec<f32>);

/// The damage the game deals this frame, if any.
#[derive(Resource, Default)]
struct Deal(Vec<f32>);

fn deal(mut commands: Commands, mut deal: ResMut<Deal>) {
    for amount in deal.0.drain(..) {
        commands.trigger(Damage {
            amount,
            from: "trap".to_owned(),
        });
    }
}

fn look(q: Query<&Health>, mut seen: ResMut<SeenAfter>) {
    for h in &q {
        seen.0.push(h.hp);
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
    .init_resource::<SeenAfter>()
    .init_resource::<Deal>()
    .init_resource::<Tally>()
    .expose_to_mods::<Health>()
    .expose_to_mods::<Tally>()
    .expose_event_to_mods::<Damage>()
    .add_systems(Update, (deal, look).chain())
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
        name: "events.ox".to_owned(),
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

fn failures(app: &mut App) -> Vec<ModFailure> {
    reports(app)
        .into_iter()
        .filter_map(|r| match r {
            ModReport::Failed(f) => Some(f),
            _ => None,
        })
        .collect()
}

/// One frame in which the game deals `amounts`.
fn frame(app: &mut App, amounts: &[f32]) {
    app.world_mut().resource_mut::<Deal>().0 = amounts.to_vec();
    app.world_mut().resource_mut::<SeenAfter>().0.clear();
    app.update();
}

fn seen_after(app: &App) -> Vec<f32> {
    app.world().resource::<SeenAfter>().0.clone()
}

fn health(app: &mut App) -> (f32, u32) {
    let mut q = app.world_mut().query::<&Health>();
    let h = q.single(app.world()).unwrap();
    (h.hp, h.hits)
}

const OBSERVER: &str = r#"
fn on_damage(damage: On<Damage>, mut q: Query<&mut Health>) {
    for mut h in &mut q {
        h.hp -= damage.amount;
        h.hits += 1;
    }
    info!("{} hit for {}", damage.event().from, damage.amount);
}

pub fn plugin(app: &mut App) {
    app.add_observer(on_damage);
}
"#;

/// The mod's observer runs once per trigger, when Bevy runs observers:
/// the game's next system sees what it changed, in the same frame. It
/// reads the event's fields through `On`, as Rust does (`damage.amount`,
/// `damage.event()`), a `String` too.
#[test]
fn a_mods_observer_runs_when_the_game_triggers() {
    let mut app = game();
    app.world_mut().spawn(Health { hp: 10.0, hits: 0 });
    let loaded = load(&mut app, OBSERVER);
    assert!(
        matches!(loaded.last(), Some(ModReport::Loaded { .. })),
        "{loaded:?}"
    );
    frame(&mut app, &[]);
    assert_eq!(health(&mut app), (10.0, 0));
    frame(&mut app, &[2.0, 3.0]);
    assert_eq!(health(&mut app), (5.0, 2));
    assert_eq!(seen_after(&app), vec![5.0]);
    let logs = logs(&mut app);
    assert!(
        logs.iter().any(|l| l.contains("trap hit for 2")),
        "{logs:?}"
    );
    assert!(failures(&mut app).is_empty());
}

/// A new version of the mod replaces its observer: each trigger runs
/// the new one, once. Unloading the mod removes it.
#[test]
fn reloading_replaces_the_observer_and_unloading_removes_it() {
    let mut app = game();
    app.world_mut().spawn(Health { hp: 10.0, hits: 0 });
    load(&mut app, OBSERVER);
    load(&mut app, &OBSERVER.replace("h.hits += 1", "h.hits += 10"));
    frame(&mut app, &[1.0]);
    assert_eq!(health(&mut app), (9.0, 10));
    app.world_mut().write_message(UnloadMod {
        name: "events.ox".to_owned(),
    });
    app.update();
    frame(&mut app, &[1.0]);
    assert_eq!(health(&mut app), (9.0, 10));
}

/// An observer that fails (here, a panic) changes nothing, is reported
/// with its name, and is disabled, as a system is (under a policy that
/// disables it; the default panics, as a Rust observer's panic would).
/// The game goes on.
#[test]
fn a_failing_observer_is_reported_and_disabled() {
    let mut app = game();
    app.insert_resource(ModFailurePolicy::Always(FailureAction::DisableSystem));
    app.world_mut().spawn(Health { hp: 10.0, hits: 0 });
    load(
        &mut app,
        r#"
fn on_damage(damage: On<Damage>, mut q: Query<&mut Health>) {
    for mut h in &mut q {
        h.hits += 1;
    }
    if damage.amount > 1.0 {
        panic!("too much: {}", damage.amount);
    }
}

pub fn plugin(app: &mut App) {
    app.add_observer(on_damage);
}
"#,
    );
    frame(&mut app, &[1.0]);
    assert_eq!(health(&mut app), (10.0, 1));
    frame(&mut app, &[5.0]);
    let failed = failures(&mut app);
    assert_eq!(failed.len(), 1, "{failed:?}");
    assert_eq!(failed[0].system, "on_damage");
    assert!(failed[0].error.contains("too much: 5"), "{failed:?}");
    // The failed call changed nothing, and the observer doesn't run again.
    assert_eq!(health(&mut app), (10.0, 1));
    frame(&mut app, &[0.5]);
    assert_eq!(health(&mut app), (10.0, 1));
    assert_eq!(seen_after(&app), vec![10.0]);
}

/// An observer runs on a fuel budget of its own, per call, as a system
/// does: one that doesn't end is stopped and reported.
#[test]
fn an_observer_that_runs_forever_is_stopped() {
    let mut app = game();
    app.world_mut().spawn(Health::default());
    load(
        &mut app,
        r#"
fn on_damage(damage: On<Damage>) {
    let mut n = 0u32;
    while damage.amount > 0.0 {
        n = n.wrapping_add(1);
    }
}

pub fn plugin(app: &mut App) {
    app.add_observer(on_damage);
}
"#,
    );
    frame(&mut app, &[1.0]);
    let failed = failures(&mut app);
    assert_eq!(failed.len(), 1, "{failed:?}");
    assert_eq!(failed[0].system, "on_damage");
}

/// `On<E>` is an observer's: a system that takes it, added to a schedule,
/// fails saying so, as Bevy refuses it.
#[test]
fn on_in_a_scheduled_system_is_refused() {
    let mut app = game();
    app.world_mut().spawn(Health::default());
    let mut seen = load(
        &mut app,
        r#"
fn on_damage(damage: On<Damage>, mut q: Query<&mut Health>) {
    for mut h in &mut q {
        h.hits += 1;
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Update, on_damage);
}
"#,
    );
    frame(&mut app, &[]);
    seen.extend(reports(&mut app));
    let failed: Vec<_> = seen
        .into_iter()
        .filter_map(|r| match r {
            ModReport::Failed(f) => Some(f),
            _ => None,
        })
        .collect();
    assert_eq!(failed.len(), 1, "{failed:?}");
    assert!(
        failed[0].error.contains("app.add_observer(on_damage)"),
        "{failed:?}"
    );
}

/// An observer of a type that isn't one of the game's events (the mod's
/// own struct, here) is reported when the mod loads: the game names the
/// events mods may observe.
#[test]
fn an_observer_of_an_event_the_game_doesnt_give_is_reported() {
    let mut app = game();
    app.insert_resource(ModFailurePolicy::Always(FailureAction::DisableSystem));
    let seen = load(
        &mut app,
        r#"
struct Mine {
    n: u32,
}

fn on_mine(mine: On<Mine>) {
    info!("{}", mine.n);
}

pub fn plugin(app: &mut App) {
    app.add_observer(on_mine);
}
"#,
    );
    let failed: Vec<_> = seen
        .into_iter()
        .filter_map(|r| match r {
            ModReport::Failed(f) => Some(f),
            _ => None,
        })
        .collect();
    assert_eq!(failed.len(), 1, "{failed:?}");
    assert!(
        failed[0]
            .error
            .contains("`Mine` isn't an event type the game gives mods"),
        "{failed:?}"
    );
}

/// An observer takes any system parameters after `On<E>` (a resource,
/// `Commands`), and runs inside `world.trigger`: its resource write is
/// there when `trigger` returns, its commands at the next flush, as a
/// Rust observer's.
#[test]
fn an_observer_runs_inside_world_trigger_with_any_parameters() {
    let mut app = game();
    load(
        &mut app,
        r#"
fn on_damage(damage: On<Damage>, mut tally: ResMut<Tally>, mut commands: Commands) {
    tally.n += damage.amount as u32;
    commands.spawn(Health { hp: damage.amount, hits: 0 });
}

pub fn plugin(app: &mut App) {
    app.add_observer(on_damage);
}
"#,
    );
    app.world_mut().trigger(Damage {
        amount: 7.0,
        from: String::new(),
    });
    assert_eq!(app.world().resource::<Tally>().n, 7);
    let mut q = app.world_mut().query::<&Health>();
    assert_eq!(q.iter(app.world()).count(), 0);
    app.world_mut().flush();
    assert_eq!(health(&mut app), (7.0, 0));
    assert!(failures(&mut app).is_empty());
}

/// A function added with both `add_observer` and `add_systems` would lose
/// one registration: the mod doesn't compile.
#[test]
fn a_function_added_as_observer_and_system_is_refused() {
    let mut app = game();
    let seen = load(
        &mut app,
        r#"
fn on_damage(damage: On<Damage>) {}

pub fn plugin(app: &mut App) {
    app.add_observer(on_damage);
    app.add_systems(Update, on_damage);
}
"#,
    );
    let message = format!("{seen:?}");
    assert!(
        message.contains("`on_damage` is added both as an observer and to a schedule"),
        "{message}"
    );
}

/// With one instance per mod, a mod's system and its observer share it:
/// the game triggers the event while the system is scheduled (from a
/// system running at the same time), and both run without a deadlock.
#[test]
fn a_system_and_an_observer_of_one_mod_share_a_single_instance() {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut app = App::new();
        app.add_plugins((
            TaskPoolPlugin::default(),
            TimePlugin,
            bevy_asset::AssetPlugin::default(),
            OxeonPlugin {
                instances_per_mod: 1,
                ..Default::default()
            },
        ))
        .init_resource::<SeenAfter>()
        .init_resource::<Deal>()
        .init_resource::<Tally>()
        .expose_to_mods::<Health>()
        .expose_to_mods::<Tally>()
        .expose_event_to_mods::<Damage>()
        // Not ordered with the mod's system: they may run together.
        .add_systems(Update, deal)
        .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(
            100,
        )));
        app.finish();
        app.cleanup();
        app.world_mut().spawn(Health::default());
        load(
            &mut app,
            r#"
fn on_damage(damage: On<Damage>, mut tally: ResMut<Tally>) {
    tally.n += 100;
}

fn tick(mut q: Query<&mut Health>) {
    for mut h in &mut q {
        h.hits += 1;
    }
}

pub fn plugin(app: &mut App) {
    app.add_observer(on_damage);
    app.add_systems(Update, tick);
}
"#,
        );
        for _ in 0..5 {
            frame(&mut app, &[1.0]);
        }
        let tally = app.world().resource::<Tally>().n;
        let (_, hits) = health(&mut app);
        tx.send((tally, hits, failures(&mut app).len())).unwrap();
    });
    let (tally, hits, failed) = rx
        .recv_timeout(Duration::from_secs(60))
        .expect("the frames finished without a deadlock");
    assert_eq!(failed, 0);
    assert_eq!(tally, 500, "the observer ran for each trigger");
    assert!(hits >= 5, "the system ran each frame: {hits}");
}
