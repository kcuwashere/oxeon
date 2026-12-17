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
    game_with(|_| {})
}

/// [`game`], with what `more` adds before it starts.
fn game_with(more: impl FnOnce(&mut App)) -> App {
    game_with_plugin(OxeonPlugin::default(), more)
}

/// [`game_with`], with `plugin` set up as the test needs.
fn game_with_plugin(plugin: OxeonPlugin, more: impl FnOnce(&mut App)) -> App {
    let mut app = App::new();
    app.add_plugins((
        TaskPoolPlugin::default(),
        TimePlugin,
        bevy_asset::AssetPlugin::default(),
        plugin,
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
    more(&mut app);
    app.finish();
    app.cleanup();
    app
}

/// Loads a mod from text; the reports until it loaded or failed.
fn load(app: &mut App, source: &str) -> Vec<ModReport> {
    load_as(app, "events.ox", source)
}

/// [`load`], under the mod name `name`.
fn load_as(app: &mut App, name: &str, source: &str) -> Vec<ModReport> {
    app.world_mut().write_message(LoadModSource {
        name: name.to_owned(),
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

/// An observer of a game type that isn't one of the game's events (a
/// component, here) is reported when the mod loads: the game names the
/// events of its own that mods may observe.
#[test]
fn an_observer_of_an_event_the_game_doesnt_give_is_reported() {
    let mut app = game();
    app.insert_resource(ModFailurePolicy::Always(FailureAction::DisableSystem));
    let seen = load(
        &mut app,
        r#"
fn on_health(health: On<Health>) {
    info!("{}", health.hp);
}

pub fn plugin(app: &mut App) {
    app.add_observer(on_health);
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
            .contains("`Health` isn't an event type the game gives mods"),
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

/// The game's event about one entity (Bevy's `EntityEvent`, its target
/// in `entity`), with another entity in a field of its own.
#[derive(EntityEvent, Reflect, Clone)]
struct Pressed {
    entity: Entity,
    by: Entity,
    times: u32,
}

/// The game with `Pressed` exposed, and `observer` (a Rust observer, or
/// none for the mod's) added.
fn pressing_game<M>(
    observer: Option<impl bevy_ecs::system::IntoObserverSystem<Pressed, M>>,
) -> App {
    game_with(|app| {
        app.expose_event_to_mods::<Pressed>();
        if let Some(observer) = observer {
            app.add_observer(observer);
        }
    })
}

/// What [`PRESSED`] does, in Rust.
fn on_pressed(
    pressed: On<Pressed>,
    mut q: Query<(Entity, &mut Health)>,
    mut tally: ResMut<Tally>,
    mut commands: Commands,
) {
    for (e, mut h) in &mut q {
        if e == pressed.entity {
            h.hits += pressed.times;
        }
        if e == pressed.by {
            h.hp -= 1.0;
        }
    }
    if pressed.event().entity == pressed.by {
        tally.n += 100;
    }
    if pressed.times > 5 {
        commands.entity(pressed.entity).despawn();
    }
}

const PRESSED: &str = r#"
fn on_pressed(
    pressed: On<Pressed>,
    mut q: Query<(Entity, &mut Health)>,
    mut tally: ResMut<Tally>,
    mut commands: Commands,
) {
    for (e, mut h) in &mut q {
        if e == pressed.entity {
            h.hits += pressed.times;
        }
        if e == pressed.by {
            h.hp -= 1.0;
        }
    }
    if pressed.event().entity == pressed.by {
        tally.n += 100;
    }
    if pressed.times > 5 {
        commands.entity(pressed.entity).despawn();
    }
}

pub fn plugin(app: &mut App) {
    app.add_observer(on_pressed);
}
"#;

/// Presses: three entities, a few triggers (one targeting the entity
/// that pressed it, one despawning its target); each entity's health
/// after, by spawn order (`None` once despawned), and the tally.
fn press(app: &mut App) -> (Vec<Option<(f32, u32)>>, u32) {
    let es: Vec<Entity> = (0..3)
        .map(|_| app.world_mut().spawn(Health { hp: 10.0, hits: 0 }).id())
        .collect();
    let presses = [(0, 1, 2), (1, 0, 3), (2, 2, 1), (1, 2, 9)];
    for (target, by, times) in presses {
        app.world_mut().commands().trigger(Pressed {
            entity: es[target],
            by: es[by],
            times,
        });
        app.update();
    }
    let healths = es
        .iter()
        .map(|e| app.world().get::<Health>(*e).map(|h| (h.hp, h.hits)))
        .collect();
    (healths, app.world().resource::<Tally>().n)
}

/// A mod's observer of an event holding entities (Bevy's `EntityEvent`)
/// gets them as `Entity` values it can compare, query by and give to
/// `commands.entity(..)`, as the same Rust observer does.
#[test]
fn an_event_holding_entities_gives_them_to_the_mods_observer() {
    let mut rust = pressing_game(Some(on_pressed));
    let expected = press(&mut rust);
    assert_eq!(
        expected,
        (vec![Some((9.0, 2)), None, Some((8.0, 1))], 100),
        "Bevy's own run"
    );
    let mut app = pressing_game(None::<fn(On<Pressed>)>);
    let loaded = load(&mut app, PRESSED);
    assert!(
        matches!(loaded.last(), Some(ModReport::Loaded { .. })),
        "{loaded:?}"
    );
    assert_eq!(press(&mut app), expected);
    assert!(failures(&mut app).is_empty());
}

/// Bevy's lifecycle events, in Rust: what [`LIFECYCLE`] does.
mod lifecycle_in_rust {
    use super::*;

    pub fn on_add(
        add: On<Add<Health>>,
        mut q: Query<(Entity, &mut Health)>,
        mut tally: ResMut<Tally>,
    ) {
        tally.n += 1;
        for (e, mut h) in &mut q {
            if e == add.entity {
                h.hits += 1;
            }
        }
    }

    pub fn on_insert(_insert: On<Insert<Health>>, mut tally: ResMut<Tally>) {
        tally.n += 1000;
    }

    pub fn on_discard(_discard: On<Discard<Health>>, mut tally: ResMut<Tally>) {
        tally.n += 10000;
    }

    pub fn on_remove(
        remove: On<Remove<Health>>,
        q: Query<(Entity, &Health)>,
        mut tally: ResMut<Tally>,
    ) {
        tally.n += 10;
        for (e, h) in &q {
            if e == remove.event().entity {
                tally.n += h.hp as u32;
            }
        }
    }

    pub fn on_despawn(_despawn: On<Despawn<Health>>, mut tally: ResMut<Tally>) {
        tally.n += 100;
    }
}

const LIFECYCLE: &str = r#"
fn on_add(add: On<Add<Health>>, mut q: Query<(Entity, &mut Health)>, mut tally: ResMut<Tally>) {
    tally.n += 1;
    for (e, mut h) in &mut q {
        if e == add.entity {
            h.hits += 1;
        }
    }
}

fn on_insert(_insert: On<Insert<Health>>, mut tally: ResMut<Tally>) {
    tally.n += 1000;
}

fn on_discard(_discard: On<Discard<Health>>, mut tally: ResMut<Tally>) {
    tally.n += 10000;
}

fn on_remove(remove: On<Remove<Health>>, q: Query<(Entity, &Health)>, mut tally: ResMut<Tally>) {
    tally.n += 10;
    for (e, h) in &q {
        if e == remove.event().entity {
            tally.n += h.hp as u32;
        }
    }
}

fn on_despawn(_despawn: On<Despawn<Health>>, mut tally: ResMut<Tally>) {
    tally.n += 100;
}

pub fn plugin(app: &mut App) {
    app.add_observer(on_add)
        .add_observer(on_insert)
        .add_observer(on_discard)
        .add_observer(on_remove)
        .add_observer(on_despawn);
}
"#;

/// A `Health`'s life: added, replaced, removed, and despawned with its
/// entity; the tally after each step, and each entity's health at the end.
fn live(app: &mut App) -> (Vec<u32>, Vec<Option<(f32, u32)>>) {
    let a = app.world_mut().spawn(Health { hp: 5.0, hits: 0 }).id();
    let b = app.world_mut().spawn_empty().id();
    let mut tallies = Vec::new();
    let mut step = |app: &mut App, f: &dyn Fn(&mut World)| {
        f(app.world_mut());
        app.update();
        tallies.push(app.world().resource::<Tally>().n);
    };
    step(app, &|_| {});
    step(app, &|w| {
        w.entity_mut(a).insert(Health { hp: 7.0, hits: 0 });
    });
    step(app, &|w| {
        w.entity_mut(b).insert(Health { hp: 3.0, hits: 0 });
        w.entity_mut(a).remove::<Health>();
    });
    let healths = [a, b]
        .iter()
        .map(|e| app.world().get::<Health>(*e).map(|h| (h.hp, h.hits)))
        .collect();
    step(app, &|w| {
        w.despawn(b);
    });
    (tallies, healths)
}

/// A mod's observers of Bevy's lifecycle events (`On<Add<T>>`,
/// `Insert`, `Discard`, `Remove`, `Despawn`) of a game's component run
/// when Rust's would, each with the entity it's about (`add.entity`),
/// and see the component as Rust's do (still there in `Remove`).
#[test]
fn a_mods_lifecycle_observers_run_as_rusts_do() {
    use lifecycle_in_rust::*;
    let mut rust = game_with(|app| {
        app.add_observer(on_add)
            .add_observer(on_insert)
            .add_observer(on_discard)
            .add_observer(on_remove)
            .add_observer(on_despawn);
    });
    let expected = live(&mut rust);
    let mut app = game();
    let loaded = load(&mut app, LIFECYCLE);
    assert!(
        matches!(loaded.last(), Some(ModReport::Loaded { .. })),
        "{loaded:?}"
    );
    assert_eq!(live(&mut app), expected);
    assert!(failures(&mut app).is_empty());
}

/// Lifecycle events of the mod's own component, from its own `Startup`
/// system: the observer is there before `Startup` runs, as a Rust
/// observer added in `plugin` is, and a `Remove` sees the component.
#[test]
fn a_mods_observer_sees_its_own_components_lifecycle() {
    let mut app = game();
    let loaded = load(
        &mut app,
        r#"
#[derive(Component)]
struct Marker {
    n: u32,
}

fn setup(mut commands: Commands) {
    commands.spawn(Marker { n: 3 });
    commands.spawn(Marker { n: 4 }).insert(Health { hp: 1.0, hits: 0 });
}

// `Add`, the operator's trait, is still there besides the event.
#[derive(Clone, Copy)]
struct N(u32);

impl std::ops::Add for N {
    type Output = N;
    fn add(self, other: N) -> N {
        N(self.0 + other.0)
    }
}

fn on_add(add: On<Add<Marker>>, q: Query<(Entity, &Marker)>, mut tally: ResMut<Tally>) {
    for (e, m) in &q {
        if e == add.entity {
            tally.n += (N(m.n) + N(0)).0;
        }
    }
}

fn on_either(_add: On<Add<(Health, Marker)>>, mut tally: ResMut<Tally>) {
    tally.n += 100;
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, setup);
    app.add_observer(on_add);
    app.add_observer(on_either);
}
"#,
    );
    assert!(
        matches!(loaded.last(), Some(ModReport::Loaded { .. })),
        "{loaded:?}"
    );
    // Each `Marker` added (3, 4); `Add<(Health, Marker)>` once per
    // insert adding either: as Rust.
    assert_eq!(app.world().resource::<Tally>().n, 3 + 4 + 300);
    assert_eq!(own_lifecycle_in_rust(), 3 + 4 + 300);
    assert!(failures(&mut app).is_empty());
}

/// What the mod in [`a_mods_observer_sees_its_own_components_lifecycle`]
/// does, in Rust: the tally after `Startup`.
fn own_lifecycle_in_rust() -> u32 {
    #[derive(Component)]
    struct Marker {
        n: u32,
    }
    fn setup(mut commands: Commands) {
        commands.spawn(Marker { n: 3 });
        commands
            .spawn(Marker { n: 4 })
            .insert(Health { hp: 1.0, hits: 0 });
    }
    fn on_add(add: On<Add<Marker>>, q: Query<(Entity, &Marker)>, mut tally: ResMut<Tally>) {
        for (e, m) in &q {
            if e == add.entity {
                tally.n += m.n;
            }
        }
    }
    fn on_either(_add: On<Add<(Health, Marker)>>, mut tally: ResMut<Tally>) {
        tally.n += 100;
    }
    let mut app = game_with(|app| {
        app.add_systems(bevy_app::Startup, setup)
            .add_observer(on_add)
            .add_observer(on_either);
    });
    app.update();
    app.world().resource::<Tally>().n
}

/// A tuple a mod spawns or inserts goes in as one bundle, as in Rust:
/// an observer of `Add<(Health, Marker)>` or `Insert<(..)>` runs once for
/// it, and one of `Add<Marker>` sees the `Health` added with it, whichever
/// comes first in the tuple. Inserts chained one by one stay apart.
#[test]
fn a_tuple_a_mod_spawns_is_one_bundle() {
    let mut app = game();
    let loaded = load(&mut app, BUNDLES);
    assert!(
        matches!(loaded.last(), Some(ModReport::Loaded { .. })),
        "{loaded:?}"
    );
    let expected = bundles_in_rust();
    assert_eq!(app.world().resource::<Tally>().n, expected);
    assert!(failures(&mut app).is_empty());
}

const BUNDLES: &str = r#"
#[derive(Component)]
struct Marker {
    n: u32,
}

fn setup(mut commands: Commands) {
    commands.spawn((Marker { n: 3 }, Health { hp: 1.0, hits: 0 }));
    commands
        .spawn(Marker { n: 4 })
        .insert((Health { hp: 2.0, hits: 0 }, Marker { n: 5 }));
    commands
        .spawn(Marker { n: 6 })
        .insert(Health { hp: 3.0, hits: 0 });
}

fn on_marker(add: On<Add<Marker>>, q: Query<(Entity, &Health)>, mut tally: ResMut<Tally>) {
    for (e, _) in &q {
        if e == add.entity {
            tally.n += 1;
        }
    }
}

fn on_both(_add: On<Add<(Health, Marker)>>, mut tally: ResMut<Tally>) {
    tally.n += 100;
}

fn on_insert(_insert: On<Insert<(Health, Marker)>>, mut tally: ResMut<Tally>) {
    tally.n += 10000;
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, setup);
    app.add_observer(on_marker);
    app.add_observer(on_both);
    app.add_observer(on_insert);
}
"#;

/// What [`BUNDLES`] does, in Rust: the tally after `Startup`.
fn bundles_in_rust() -> u32 {
    #[derive(Component)]
    struct Marker {
        #[allow(dead_code)]
        n: u32,
    }
    fn setup(mut commands: Commands) {
        commands.spawn((Marker { n: 3 }, Health { hp: 1.0, hits: 0 }));
        commands
            .spawn(Marker { n: 4 })
            .insert((Health { hp: 2.0, hits: 0 }, Marker { n: 5 }));
        commands
            .spawn(Marker { n: 6 })
            .insert(Health { hp: 3.0, hits: 0 });
    }
    fn on_marker(add: On<Add<Marker>>, q: Query<(Entity, &Health)>, mut tally: ResMut<Tally>) {
        for (e, _) in &q {
            if e == add.entity {
                tally.n += 1;
            }
        }
    }
    fn on_both(_add: On<Add<(Health, Marker)>>, mut tally: ResMut<Tally>) {
        tally.n += 100;
    }
    fn on_insert(_insert: On<Insert<(Health, Marker)>>, mut tally: ResMut<Tally>) {
        tally.n += 10000;
    }
    let mut app = game_with(|app| {
        app.add_systems(bevy_app::Startup, setup)
            .add_observer(on_marker)
            .add_observer(on_both)
            .add_observer(on_insert);
    });
    app.update();
    app.world().resource::<Tally>().n
}

/// A bundle holding a component twice is reported, as Bevy panics at
/// it, and nothing of the call is done.
#[test]
fn a_bundle_holding_a_component_twice_is_reported() {
    let mut app = game();
    let loaded = load(
        &mut app,
        r#"
fn setup(mut commands: Commands) {
    commands.spawn(Health { hp: 9.0, hits: 0 });
    commands.spawn((Health { hp: 1.0, hits: 0 }, Health { hp: 2.0, hits: 0 }));
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, setup);
}
"#,
    );
    let failed = failed(loaded);
    assert_eq!(failed.len(), 1, "{failed:?}");
    assert!(
        failed[0].error.contains("a bundle has `Health` twice"),
        "{failed:?}"
    );
    let mut q = app.world_mut().query::<&Health>();
    assert_eq!(q.iter(app.world()).count(), 0);
    // Rust: Bevy panics.
    let rust = std::panic::catch_unwind(|| {
        let mut world = World::new();
        world.spawn((Health { hp: 1.0, hits: 0 }, Health { hp: 2.0, hits: 0 }));
    });
    assert!(rust.is_err());
}

/// A lifecycle event of a type that isn't a component (Rust doesn't
/// compile it: `u32: Component` isn't satisfied) is reported, and the
/// observer doesn't run.
#[test]
fn a_lifecycle_event_of_a_non_component_is_reported() {
    let mut app = game();
    app.insert_resource(ModFailurePolicy::Always(FailureAction::DisableSystem));
    let seen = load(
        &mut app,
        r#"
fn on_plain(plain: On<Add<u32>>) {
    info!("{:?}", plain.entity);
}

pub fn plugin(app: &mut App) {
    app.add_observer(on_plain);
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
            .contains("`u32` isn't one of the game's components or a struct the mod declares"),
        "{failed:?}"
    );
}

/// The failures among `seen`.
fn failed(seen: Vec<ModReport>) -> Vec<ModFailure> {
    seen.into_iter()
        .filter_map(|r| match r {
            ModReport::Failed(f) => Some(f),
            _ => None,
        })
        .collect()
}

/// A lifecycle event naming no component (`Add<()>`) is refused when the
/// mod loads: Bevy would run it for every component added to any entity,
/// the game's hidden ones too.
#[test]
fn a_lifecycle_event_of_no_component_is_refused() {
    let mut app = game();
    app.insert_resource(ModFailurePolicy::Always(FailureAction::DisableSystem));
    let failed = failed(load(
        &mut app,
        r#"
fn on_any(any: On<Add<()>>, mut tally: ResMut<Tally>) {
    tally.n += 1;
}

pub fn plugin(app: &mut App) {
    app.add_observer(on_any);
}
"#,
    ));
    assert_eq!(failed.len(), 1, "{failed:?}");
    assert!(
        failed[0].error.contains("`Add<()>` names no component"),
        "{failed:?}"
    );
    app.world_mut().spawn(Health::default());
    app.update();
    assert_eq!(app.world().resource::<Tally>().n, 0);
}

/// The mod's own type named as a lifecycle event (`mine::Remove<T>`) is
/// its own, as in Rust: not Bevy's event, so not observed as one.
#[test]
fn a_mods_own_type_named_as_a_lifecycle_event_is_its_own() {
    let mut app = game();
    app.insert_resource(ModFailurePolicy::Always(FailureAction::DisableSystem));
    let seen = load(
        &mut app,
        r#"
mod mine {
    pub struct Remove<T> {
        of: std::marker::PhantomData<T>,
    }
}

fn on_remove(_remove: On<mine::Remove<Health>>, mut tally: ResMut<Tally>) {
    tally.n += 1;
}

pub fn plugin(app: &mut App) {
    app.add_observer(on_remove);
}
"#,
    );
    let failed = failed(seen);
    assert_eq!(failed.len(), 1, "{failed:?}");
    assert!(
        failed[0]
            .error
            .contains("`mine::Remove<Health>` isn't an event type the game gives mods"),
        "{failed:?}"
    );
    let e = app.world_mut().spawn(Health::default()).id();
    app.world_mut().entity_mut(e).remove::<Health>();
    app.update();
    assert_eq!(app.world().resource::<Tally>().n, 0);
}

/// A lifecycle event of the mod's own component owning memory: observed
/// as any other's.
#[test]
fn a_lifecycle_event_of_a_component_owning_memory_is_observed() {
    let mut app = game();
    app.insert_resource(ModFailurePolicy::Always(FailureAction::DisableSystem));
    let reports = load(
        &mut app,
        r#"
#[derive(Component)]
struct Named {
    name: String,
}

fn on_named(add: On<Add<Named>>, q: Query<&Named>) {
    if let Ok(n) = q.get(add.entity) {
        info!("added {}", n.name);
    }
}

fn spawn(mut commands: Commands) {
    commands.spawn(Named { name: String::from("ünï") });
}

pub fn plugin(app: &mut App) {
    app.add_observer(on_named);
    app.add_systems(Startup, spawn);
}
"#,
    );
    assert!(failed(reports).is_empty());
    app.update();
    assert!(logs(&mut app).contains(&"added ünï".to_owned()));
}

const COUNT_ADDS: &str = r#"
fn on_add(_add: On<Add<Health>>, mut tally: ResMut<Tally>) {
    tally.n += 1;
}

pub fn plugin(app: &mut App) {
    app.add_observer(on_add);
}
"#;

/// Unloads mod `name`: gone once its asset is (the frame after).
fn unload(app: &mut App, name: &str) {
    app.world_mut().write_message(UnloadMod {
        name: name.to_owned(),
    });
    app.update();
    app.update();
}

/// Adds a `Health`; the tally after.
fn add_health(app: &mut App) -> u32 {
    app.world_mut().spawn(Health::default());
    app.update();
    app.world().resource::<Tally>().n
}

/// Reloading a mod replaces its lifecycle observer (each add runs the new
/// one, once), and unloading it removes it.
#[test]
fn reloading_and_unloading_a_mod_replaces_and_removes_its_lifecycle_observer() {
    let mut app = game();
    load(&mut app, COUNT_ADDS);
    assert_eq!(add_health(&mut app), 1);
    load(&mut app, &COUNT_ADDS.replace("+= 1", "+= 10"));
    assert_eq!(add_health(&mut app), 11);
    unload(&mut app, "events.ox");
    assert_eq!(add_health(&mut app), 11);
    assert!(failures(&mut app).is_empty());
}

/// Two mods observing the same component's lifecycle each run, once per
/// event; unloading one leaves the other's.
#[test]
fn two_mods_lifecycle_observers_of_one_component_both_run() {
    let mut app = game();
    load_as(&mut app, "one.ox", COUNT_ADDS);
    load_as(&mut app, "two.ox", &COUNT_ADDS.replace("+= 1", "+= 10"));
    assert_eq!(add_health(&mut app), 11);
    unload(&mut app, "one.ox");
    assert_eq!(add_health(&mut app), 21);
    assert!(failures(&mut app).is_empty());
}

/// A lifecycle event named by its path (`bevy::prelude::Add`) is Bevy's.
#[test]
fn a_lifecycle_event_by_its_path_is_observed() {
    let mut app = game();
    let loaded = load(
        &mut app,
        &COUNT_ADDS.replace("On<Add<Health>>", "On<bevy::prelude::Add<Health>>"),
    );
    assert!(
        matches!(loaded.last(), Some(ModReport::Loaded { .. })),
        "{loaded:?}"
    );
    assert_eq!(add_health(&mut app), 1);
    assert!(failures(&mut app).is_empty());
}

/// The `Damage` events the game's own observer heard.
#[derive(Resource, Default)]
struct Heard(Vec<(f32, String)>);

fn hear(damage: On<Damage>, mut heard: ResMut<Heard>) {
    heard.0.push((damage.amount, damage.from.clone()));
}

/// [`game`], with the game's own observer of `Damage`.
fn hearing_game() -> App {
    game_with(|app| {
        app.init_resource::<Heard>().add_observer(hear);
    })
}

const TRIGGERS_DAMAGE: &str = r#"
fn hurt(mut commands: Commands) {
    commands.trigger(Damage { amount: 2.5, from: "mod".to_string() });
    commands.trigger(Damage { amount: 1.0, from: String::from("again") });
}

fn on_damage(damage: On<Damage>, mut tally: ResMut<Tally>) {
    tally.n += (damage.amount * 2.0) as u32;
}

pub fn plugin(app: &mut App) {
    app.add_systems(Update, hurt);
    app.add_observer(on_damage);
}
"#;

/// A mod triggers the game's event (`commands.trigger`, as Rust does):
/// the game's observers and the mod's run, once each per trigger, in
/// order, when the system's commands apply.
#[test]
fn a_mod_triggers_the_games_event() {
    let mut app = hearing_game();
    let loaded = load(&mut app, TRIGGERS_DAMAGE);
    assert!(
        matches!(loaded.last(), Some(ModReport::Loaded { .. })),
        "{loaded:?}"
    );
    app.world_mut().resource_mut::<Heard>().0.clear();
    app.world_mut().resource_mut::<Tally>().n = 0;
    frame(&mut app, &[]);
    let heard = app.world().resource::<Heard>().0.clone();
    let tally = app.world().resource::<Tally>().n;
    assert_eq!((heard, tally), triggers_damage_in_rust());
    assert!(failures(&mut app).is_empty());
}

/// What the mod in [`a_mod_triggers_the_games_event`] does in one frame,
/// in Rust.
fn triggers_damage_in_rust() -> (Vec<(f32, String)>, u32) {
    fn hurt(mut commands: Commands) {
        commands.trigger(Damage {
            amount: 2.5,
            from: "mod".to_string(),
        });
        commands.trigger(Damage {
            amount: 1.0,
            from: String::from("again"),
        });
    }
    fn on_damage(damage: On<Damage>, mut tally: ResMut<Tally>) {
        tally.n += (damage.amount * 2.0) as u32;
    }
    let mut app = hearing_game();
    app.add_systems(Update, hurt).add_observer(on_damage);
    app.update();
    (
        app.world().resource::<Heard>().0.clone(),
        app.world().resource::<Tally>().n,
    )
}

const OWN_EVENT: &str = r#"
#[derive(Event)]
struct Ping {
    n: u32,
    to: Entity,
}

fn setup(mut commands: Commands) {
    let e = commands.spawn(Health { hp: 1.0, hits: 0 }).id();
    commands.trigger(Ping { n: 3, to: e });
}

fn on_ping(ping: On<Ping>, mut q: Query<(Entity, &mut Health)>, mut tally: ResMut<Tally>) {
    for (e, mut h) in &mut q {
        if e == ping.to {
            h.hits += ping.n;
        }
    }
    tally.n += ping.event().n;
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, setup);
    app.add_observer(on_ping);
}
"#;

/// A mod declares an event of its own and triggers it: its observer runs
/// with the event's fields, an entity the same system spawned among them,
/// as in Rust.
#[test]
fn a_mods_own_event_runs_its_observer() {
    let mut app = game();
    let loaded = load(&mut app, OWN_EVENT);
    assert!(
        matches!(loaded.last(), Some(ModReport::Loaded { .. })),
        "{loaded:?}"
    );
    let tally = app.world().resource::<Tally>().n;
    assert_eq!((health(&mut app), tally), own_event_in_rust());
    assert!(failures(&mut app).is_empty());
}

/// What the mod in [`a_mods_own_event_runs_its_observer`] does, in Rust:
/// the health and the tally after `Startup`.
fn own_event_in_rust() -> ((f32, u32), u32) {
    #[derive(Event)]
    struct Ping {
        n: u32,
        to: Entity,
    }
    fn setup(mut commands: Commands) {
        let e = commands.spawn(Health { hp: 1.0, hits: 0 }).id();
        commands.trigger(Ping { n: 3, to: e });
    }
    fn on_ping(ping: On<Ping>, mut q: Query<(Entity, &mut Health)>, mut tally: ResMut<Tally>) {
        for (e, mut h) in &mut q {
            if e == ping.to {
                h.hits += ping.n;
            }
        }
        tally.n += ping.event().n;
    }
    let mut app = game_with(|app| {
        app.add_systems(bevy_app::Startup, setup)
            .add_observer(on_ping);
    });
    app.update();
    let tally = app.world().resource::<Tally>().n;
    (health(&mut app), tally)
}

const SENDS_PING: &str = r#"
#[derive(Event)]
struct Ping {
    n: u32,
}

fn send(mut commands: Commands) {
    commands.trigger(Ping { n: 2 });
}

pub fn plugin(app: &mut App) {
    app.add_systems(Update, send);
}
"#;

const HEARS_PING: &str = r#"
#[derive(Event)]
struct Ping {
    n: u32,
}

fn on_ping(ping: On<Ping>, mut tally: ResMut<Tally>) {
    tally.n += ping.n;
}

pub fn plugin(app: &mut App) {
    app.add_observer(on_ping);
}
"#;

/// Mods that declare the same event (its name and layout, as for their
/// own messages) talk through it: one triggers, the other's observer
/// runs. A mod whose `Ping` is laid out otherwise doesn't hear it.
#[test]
fn mods_declaring_the_same_event_talk_through_it() {
    let mut app = game();
    load_as(&mut app, "hears.ox", HEARS_PING);
    load_as(
        &mut app,
        "other.ox",
        &HEARS_PING
            .replace("n: u32", "n: u64")
            .replace("tally.n += ping.n", "tally.n += 100"),
    );
    load_as(&mut app, "sends.ox", SENDS_PING);
    app.world_mut().resource_mut::<Tally>().n = 0;
    frame(&mut app, &[]);
    frame(&mut app, &[]);
    assert_eq!(app.world().resource::<Tally>().n, 4);
    // Once the observing mod is gone, nothing hears.
    unload(&mut app, "hears.ox");
    let n = app.world().resource::<Tally>().n;
    frame(&mut app, &[]);
    assert_eq!(app.world().resource::<Tally>().n, n);
    assert!(failures(&mut app).is_empty());
}

/// An observer that triggers the event it observes would never end (in
/// Rust, the stack overflows): the call nested too deep fails and is
/// reported, and the game goes on.
#[test]
fn an_observer_triggering_its_own_event_forever_is_stopped() {
    let mut app = game();
    app.insert_resource(ModFailurePolicy::Always(FailureAction::DisableSystem));
    let loaded = load(
        &mut app,
        r#"
#[derive(Event)]
struct Ping {
    n: u32,
}

fn start(mut commands: Commands) {
    commands.trigger(Ping { n: 0 });
}

fn on_ping(ping: On<Ping>, mut commands: Commands, mut tally: ResMut<Tally>) {
    tally.n += 1;
    commands.trigger(Ping { n: ping.n + 1 });
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, start);
    app.add_observer(on_ping);
}
"#,
    );
    let mut seen = loaded;
    seen.extend(reports(&mut app));
    let failed = failed(seen);
    assert_eq!(failed.len(), 1, "{failed:?}");
    assert_eq!(failed[0].system, "on_ping");
    assert!(failed[0].error.contains("nested 64 deep"), "{failed:?}");
    // The observers nested 1 to 63 deep ran; the one 64 deep, whose
    // trigger would go deeper, failed and changed nothing.
    let n = app.world().resource::<Tally>().n;
    assert_eq!(n, 63);
    frame(&mut app, &[]);
    assert_eq!(app.world().resource::<Tally>().n, n);
}

/// Observers that trigger two events for each they observe would double
/// them at each level: mods' triggers in a frame are limited, all
/// together, and the call past the limit fails, changing nothing.
#[test]
fn mods_triggering_ever_more_events_are_stopped() {
    let mut app = game();
    app.insert_resource(ModFailurePolicy::Always(FailureAction::DisableSystem));
    let mut seen = load(
        &mut app,
        r#"
#[derive(Event)]
struct Ping {
    n: u32,
}

fn start(mut commands: Commands) {
    commands.trigger(Ping { n: 0 });
}

fn on_ping(ping: On<Ping>, mut commands: Commands, mut tally: ResMut<Tally>) {
    tally.n += 1;
    if ping.n < 40 {
        commands.trigger(Ping { n: ping.n + 1 });
        commands.trigger(Ping { n: ping.n + 1 });
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, start);
    app.add_observer(on_ping);
}
"#,
    );
    seen.extend(reports(&mut app));
    let failed = failed(seen);
    assert_eq!(failed.len(), 1, "{failed:?}");
    assert_eq!(failed[0].system, "on_ping");
    assert_eq!(
        failed[0].error,
        "triggers more than 10000 events in a frame, with the other mods' triggers"
    );
    assert!(app.world().resource::<Tally>().n <= 10_000);
}

/// A mod triggers only events: the game's component isn't one (Rust
/// doesn't compile it: `Health: Event` isn't satisfied). The call fails
/// saying so, changing nothing.
#[test]
fn triggering_a_game_type_that_isnt_an_event_is_reported() {
    let mut app = game();
    app.insert_resource(ModFailurePolicy::Always(FailureAction::DisableSystem));
    let mut seen = load(
        &mut app,
        r#"
fn start(mut commands: Commands, mut tally: ResMut<Tally>) {
    tally.n += 1;
    commands.trigger(Health { hp: 1.0, hits: 0 });
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, start);
}
"#,
    );
    seen.extend(reports(&mut app));
    let failed = failed(seen);
    assert_eq!(failed.len(), 1, "{failed:?}");
    assert!(
        failed[0]
            .error
            .contains("`Health` isn't an event type the game gives mods"),
        "{failed:?}"
    );
    assert_eq!(app.world().resource::<Tally>().n, 0);
}

/// The host's event (`expose_host_event_to_mods`): only the game triggers
/// it. A mod's observer hears it; a mod's trigger of it fails the call,
/// changing nothing.
#[derive(Event, Reflect, Clone)]
struct Announced {
    n: u32,
}

#[test]
fn a_host_event_is_observed_but_never_triggered_by_mods() {
    let mut app = game_with(|app| {
        app.expose_host_event_to_mods::<Announced>();
    });
    app.insert_resource(ModFailurePolicy::Always(FailureAction::DisableSystem));
    let mut seen = load(
        &mut app,
        r#"
fn on_announced(a: On<Announced>, mut tally: ResMut<Tally>) {
    tally.n += a.n;
}

fn forge(mut commands: Commands, mut tally: ResMut<Tally>) {
    tally.n += 100;
    commands.trigger(Announced { n: 1000 });
}

pub fn plugin(app: &mut App) {
    app.add_observer(on_announced);
    app.add_systems(Update, forge);
}
"#,
    );
    seen.extend(reports(&mut app));
    let failed = failed(seen);
    assert_eq!(failed.len(), 1, "{failed:?}");
    assert!(
        failed[0]
            .error
            .contains("`Announced` is triggered only by the host: mods observe it"),
        "{failed:?}"
    );
    assert_eq!(app.world().resource::<Tally>().n, 0);
    // (A mod whose call failed runs nothing more in that frame.)
    app.update();
    app.world_mut().trigger(Announced { n: 7 });
    assert_eq!(app.world().resource::<Tally>().n, 7);
}

/// [`pressing_game`] with the game's own observer of `Pressed`, a mod
/// loaded from `source` and its failures disabling the system; what it
/// loaded.
fn pressing_with_mod(source: &str) -> (App, Vec<ModReport>) {
    let mut app = pressing_game(Some(on_pressed));
    app.insert_resource(ModFailurePolicy::Always(FailureAction::DisableSystem));
    app.world_mut().spawn(Health { hp: 10.0, hits: 0 });
    let mut seen = load(&mut app, source);
    app.update();
    seen.extend(reports(&mut app));
    (app, seen)
}

/// A mod triggers the game's `EntityEvent` at any entity in the world, as
/// its `insert` and `despawn` reach any: one it didn't spawn (the game's,
/// from a query) too. The game's observer runs for it, as in Rust.
#[test]
fn a_mod_triggers_the_games_entity_event_at_an_entity_it_didnt_spawn() {
    let (mut app, seen) = pressing_with_mod(
        r#"
fn press(mut commands: Commands, q: Query<(Entity, &Health)>) {
    for (e, _) in &q {
        commands.trigger(Pressed { entity: e, by: e, times: 2 });
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, press);
}
"#,
    );
    assert!(failed(seen).is_empty());
    // `on_pressed`: two hits on the target, 1 hp off the presser, and
    // 100 on the tally as it pressed itself.
    assert_eq!(health(&mut app), (9.0, 2));
    assert_eq!(app.world().resource::<Tally>().n, 100);
}

/// The failure a mod's call that triggers `Pressed` at a stale entity
/// reports: the game's observer didn't run (the tally is still 0).
fn assert_stale_target_reported(app: &App, seen: Vec<ModReport>) {
    let failed = failed(seen);
    assert_eq!(failed.len(), 1, "{failed:?}");
    assert_eq!(failed[0].system, "press");
    assert!(
        failed[0]
            .error
            .contains("`Pressed`'s `entity` isn't in the world"),
        "{failed:?}"
    );
    assert_eq!(app.world().resource::<Tally>().n, 0);
}

/// An entity the mod despawned before triggering an event at it is stale:
/// Bevy's observers, the game's among them, would act on an entity that's
/// gone. The trigger fails, reported, and the game goes on.
#[test]
fn a_mod_triggering_at_a_despawned_entity_is_reported() {
    let (app, seen) = pressing_with_mod(
        r#"
fn press(mut commands: Commands, q: Query<(Entity, &Health)>) {
    for (e, _) in &q {
        commands.entity(e).despawn();
        commands.trigger(Pressed { entity: e, by: e, times: 2 });
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, press);
}
"#,
    );
    assert_stale_target_reported(&app, seen);
}

/// `Entity::PLACEHOLDER` is never in the world: an event at it fails too.
#[test]
fn a_mod_triggering_at_the_placeholder_entity_is_reported() {
    let (app, seen) = pressing_with_mod(
        r#"
fn press(mut commands: Commands, q: Query<(Entity, &Health)>) {
    for (e, _) in &q {
        commands.trigger(Pressed { entity: Entity::PLACEHOLDER, by: e, times: 2 });
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, press);
}
"#,
    );
    assert_stale_target_reported(&app, seen);
}

/// Two of the game's events, each observed by the other side: a mod's
/// observer of `Hit` triggers `Bounce`, whose Rust observer triggers
/// `Hit` again.
#[derive(Event, Reflect, Clone)]
struct Hit {
    n: u32,
}

#[derive(Event, Reflect, Clone)]
struct Bounce {
    n: u32,
}

fn bounce(bounce: On<Bounce>, mut commands: Commands) {
    commands.trigger(Hit { n: bounce.n + 1 });
}

/// A loop through the game's observer and a mod's (the mod's observer
/// triggers what the game's observer answers with a trigger of the
/// mod's event) nests as deep as one within the mod: the mod's
/// observer 64 deep fails, reported, and the loop ends, without the
/// stack overflowing or the frame never ending.
#[test]
fn a_trigger_loop_through_the_games_observer_is_stopped() {
    let mut app = game_with(|app| {
        app.expose_event_to_mods::<Hit>()
            .expose_event_to_mods::<Bounce>()
            .add_observer(bounce);
    });
    app.insert_resource(ModFailurePolicy::Always(FailureAction::DisableSystem));
    let loaded = load(
        &mut app,
        r#"
fn on_hit(hit: On<Hit>, mut commands: Commands, mut tally: ResMut<Tally>) {
    tally.n += 1;
    commands.trigger(Bounce { n: hit.n });
}

pub fn plugin(app: &mut App) {
    app.add_observer(on_hit);
}
"#,
    );
    assert!(failed(loaded).is_empty());
    app.world_mut().resource_mut::<Tally>().n = 0;
    app.world_mut().commands().trigger(Hit { n: 0 });
    app.update();
    let failed = failures(&mut app);
    assert_eq!(failed.len(), 1, "{failed:?}");
    assert_eq!(failed[0].system, "on_hit");
    assert!(failed[0].error.contains("nested 64 deep"), "{failed:?}");
    // The game's trigger runs the observer at depth 0, each loop one
    // deeper: 0 to 63 ran, the one 64 deep failed.
    assert_eq!(app.world().resource::<Tally>().n, 64);
}

/// A mod's `commands.trigger` needs the `commands` capability, as its
/// other commands do: without it, the mod is refused when it loads.
#[test]
fn a_trigger_without_the_commands_capability_is_refused() {
    let mut capabilities = oxeon_runtime::Capabilities::ALL;
    capabilities.commands = false;
    let plugin = OxeonPlugin {
        runtime: oxeon_runtime::RuntimeConfig {
            capabilities,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut app = game_with_plugin(plugin, |app| {
        app.init_resource::<Heard>().add_observer(hear);
    });
    let mut seen = Vec::new();
    app.world_mut().write_message(LoadModSource {
        name: "events.ox".to_owned(),
        source: r#"
fn hurt(mut commands: Commands) {
    commands.trigger(Damage { amount: 1.0, from: String::new() });
}

pub fn plugin(app: &mut App) {
    app.add_systems(Update, hurt);
}
"#
        .to_owned(),
    });
    for _ in 0..5 {
        app.update();
        seen.extend(reports(&mut app));
    }
    assert!(
        !seen.iter().any(|r| matches!(r, ModReport::Loaded { .. })),
        "{seen:?}"
    );
    let text = format!("{seen:?}");
    assert!(text.contains("`commands`"), "{text}");
    assert!(app.world().resource::<Heard>().0.is_empty());
}

/// Two mods declaring an event by the same name but laid out otherwise
/// declare two events: the one's trigger runs no observer of the other's,
/// and neither fails.
#[test]
fn an_own_event_laid_out_otherwise_is_another_event() {
    let mut app = game();
    load_as(
        &mut app,
        "other.ox",
        &HEARS_PING.replace("n: u32", "n: u32,\n    m: u8"),
    );
    load_as(&mut app, "sends.ox", SENDS_PING);
    app.world_mut().resource_mut::<Tally>().n = 0;
    frame(&mut app, &[]);
    frame(&mut app, &[]);
    assert_eq!(app.world().resource::<Tally>().n, 0);
    assert!(failures(&mut app).is_empty());
}

/// A mod triggers events from its systems and observers only, where the
/// limits on triggers apply: `plugin` has no `Commands` (Bevy's `App`
/// has none to give), and it can't make one: `Commands`'s field is
/// private (E0451), so the mod doesn't compile. (The host still refuses a
/// trigger from `plugin`, for a module compiled some other way.)
#[test]
fn a_trigger_from_plugin_is_refused() {
    let mut app = game();
    let seen = load(
        &mut app,
        r#"
#[derive(Event)]
struct Ping {
    n: u32,
}

fn on_ping(ping: On<Ping>, mut tally: ResMut<Tally>) {
    tally.n += ping.n;
}

pub fn plugin(app: &mut App) {
    app.add_observer(on_ping);
    let mut commands = Commands { unused: 0 };
    commands.trigger(Ping { n: 1 });
}
"#,
    );
    let errors: Vec<&String> = seen
        .iter()
        .flat_map(|r| match r {
            ModReport::CompileFailed { errors, .. } => errors.iter().collect(),
            _ => Vec::new(),
        })
        .collect();
    assert!(
        errors
            .iter()
            .any(|e| e.contains("field `unused` of struct `Commands` is private")),
        "{seen:?}"
    );
    app.update();
    assert_eq!(app.world().resource::<Tally>().n, 0);
}

/// A module that triggers from `plugin` anyway (the compiler refuses
/// building `Commands` there, and a mod can't forge one through a raw
/// pointer: reading through one isn't there yet) is refused by the host,
/// which is the boundary. The module is a mod compiled ahead of time whose
/// `plugin` export is swapped for a function that takes `&mut Commands`:
/// both take one pointer.
#[test]
fn a_trigger_from_plugin_in_a_patched_module_is_refused_by_the_host() {
    let dir = std::env::temp_dir().join(format!("oxeon-plugin-trigger-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut app = App::new();
    app.add_plugins((
        TaskPoolPlugin::default(),
        TimePlugin,
        bevy_asset::AssetPlugin {
            file_path: dir.to_str().unwrap().into(),
            ..Default::default()
        },
        OxeonPlugin::default(),
    ));
    app.finish();
    app.cleanup();
    let prelude = app
        .world()
        .resource::<oxeon::OxeonBindings>()
        .prelude
        .clone();
    let source = r#"
#[derive(Event)]
struct Ping {
    n: u32,
}

pub fn plugin(app: &mut App) {}

pub fn plugix(commands: &mut Commands) {
    commands.trigger(Ping { n: 1 });
}
"#;
    let mut compiled = oxeon_compiler::compile_with_prelude(source, &prelude).unwrap();
    // Swap the exports' names (of one length, so the module stays valid).
    let swap = |wasm: &mut Vec<u8>, from: &[u8], to: &[u8]| {
        let mut found = 0;
        for i in 0..wasm.len().saturating_sub(from.len() - 1) {
            if &wasm[i..i + from.len()] == from {
                wasm[i..i + from.len()].copy_from_slice(to);
                found += 1;
            }
        }
        assert!(
            found > 0,
            "no {:?} in the module",
            String::from_utf8_lossy(from)
        );
    };
    swap(&mut compiled.wasm, b"plugin", b"plugiy");
    swap(&mut compiled.wasm, b"plugix", b"plugin");
    std::fs::write(
        dir.join("trigger.wasm"),
        oxeon_compiler::metadata::embed(&compiled, &prelude),
    )
    .unwrap();
    let handle = app
        .world()
        .resource::<bevy_asset::AssetServer>()
        .load::<OxeonSource>("trigger.wasm");
    app.world_mut().spawn(OxeonMod(handle));
    let mut seen = Vec::new();
    for _ in 0..200 {
        app.update();
        seen.extend(reports(&mut app));
        if !seen.is_empty() {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    std::fs::remove_dir_all(&dir).ok();
    assert!(
        seen.iter().any(|r| matches!(r, ModReport::Failed(f)
            if f.system == "plugin" && f.error.contains("`plugin` triggers an event"))),
        "{seen:?}"
    );
}

/// The game's bindings name an event (from a bindings file, say) it
/// didn't expose in this run: a mod's trigger of it fails saying so,
/// rather than passing it as the mod's own event.
#[test]
fn a_trigger_of_an_event_in_the_bindings_but_not_exposed_is_reported() {
    let mut app = game();
    app.insert_resource(ModFailurePolicy::Always(FailureAction::DisableSystem));
    {
        let mut bindings = app.world_mut().resource_mut::<oxeon::OxeonBindings>();
        bindings
            .events
            .insert("Ghost".to_owned(), std::any::TypeId::of::<Hit>());
        bindings
            .prelude
            .push_str("#[derive(Event)]\npub struct Ghost {\n    pub n: u32,\n}\n");
    }
    let mut seen = load(
        &mut app,
        r#"
fn start(mut commands: Commands, mut tally: ResMut<Tally>) {
    tally.n += 1;
    commands.trigger(Ghost { n: 1 });
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, start);
}
"#,
    );
    seen.extend(reports(&mut app));
    let failed = failed(seen);
    assert_eq!(failed.len(), 1, "{failed:?}");
    assert!(
        failed[0].error.contains(
            "`Ghost` is one of the game's events in its bindings, but the game didn't expose it"
        ),
        "{failed:?}"
    );
    assert_eq!(app.world().resource::<Tally>().n, 0);
}

/// What [`OBSERVE_ONE`] does, in Rust: observes the first of two
/// entities it spawns, for the game's `Pressed` and for `Remove<Health>`.
mod observe_one_in_rust {
    use super::*;

    pub fn setup(mut commands: Commands) {
        commands
            .spawn(Health { hp: 10.0, hits: 0 })
            .observe(on_pressed)
            .observe(on_remove);
        commands.spawn(Health { hp: 20.0, hits: 0 });
    }

    pub fn on_pressed(
        pressed: On<Pressed>,
        mut q: Query<(Entity, &mut Health)>,
        mut tally: ResMut<Tally>,
    ) {
        tally.n += pressed.times;
        for (e, mut h) in &mut q {
            if e == pressed.entity {
                h.hits += 1;
            }
        }
    }

    pub fn on_remove(_remove: On<Remove<Health>>, mut tally: ResMut<Tally>) {
        tally.n += 1000;
    }
}

const OBSERVE_ONE: &str = r#"
fn setup(mut commands: Commands) {
    commands
        .spawn(Health { hp: 10.0, hits: 0 })
        .observe(on_pressed)
        .observe(on_remove);
    commands.spawn(Health { hp: 20.0, hits: 0 });
}

fn on_pressed(pressed: On<Pressed>, mut q: Query<(Entity, &mut Health)>, mut tally: ResMut<Tally>) {
    tally.n += pressed.times;
    for (e, mut h) in &mut q {
        if e == pressed.entity {
            h.hits += 1;
        }
    }
}

fn on_remove(_remove: On<Remove<Health>>, mut tally: ResMut<Tally>) {
    tally.n += 1000;
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, setup);
}
"#;

/// The game's observers (Bevy's `Observer` entities).
fn observers(app: &mut App) -> usize {
    let mut q = app.world_mut().query::<&bevy_ecs::observer::Observer>();
    q.iter(app.world()).count()
}

/// Presses each `Health` entity, by its `hp` (1, then 10 times), then
/// removes their `Health`s, then despawns them; the tally and hits after
/// each step, and the observers left at the end.
fn press_each(app: &mut App) -> (Vec<(u32, Vec<u32>)>, usize) {
    let mut q = app.world_mut().query::<(Entity, &Health)>();
    let mut es: Vec<(f32, Entity)> = q.iter(app.world()).map(|(e, h)| (h.hp, e)).collect();
    es.sort_by(|a, b| a.0.total_cmp(&b.0));
    let es: Vec<Entity> = es.into_iter().map(|(_, e)| e).collect();
    let mut steps = Vec::new();
    let mut step = |app: &mut App| {
        app.update();
        let hits = es
            .iter()
            .map(|e| app.world().get::<Health>(*e).map_or(0, |h| h.hits))
            .collect();
        steps.push((app.world().resource::<Tally>().n, hits));
    };
    for (e, times) in es.iter().zip([1, 10]) {
        app.world_mut().commands().trigger(Pressed {
            entity: *e,
            by: *e,
            times,
        });
        step(app);
    }
    for e in &es {
        app.world_mut().entity_mut(*e).remove::<Health>();
    }
    step(app);
    // Pressed again after: the observer is still there.
    app.world_mut().commands().trigger(Pressed {
        entity: es[0],
        by: es[0],
        times: 100,
    });
    step(app);
    for e in &es {
        app.world_mut().despawn(*e);
    }
    step(app);
    (steps, observers(app))
}

/// A mod observes one entity (`commands.entity(e).observe(..)`, here on
/// the entity it spawns): the observer runs only for events targeting
/// it, the game's `EntityEvent`s and lifecycle events both, and is
/// despawned with it, as in Rust.
#[test]
fn a_mods_observer_of_one_entity_runs_for_it_only() {
    let mut rust = pressing_game(None::<fn(On<Pressed>)>);
    rust.add_systems(bevy_app::Startup, observe_one_in_rust::setup);
    rust.update();
    let base = observers(&mut rust);
    let expected = press_each(&mut rust);
    assert_eq!(
        expected,
        (
            vec![
                (1, vec![1, 0]),
                (1, vec![1, 0]),
                (1001, vec![0, 0]),
                (1101, vec![0, 0]),
                (1101, vec![0, 0]),
            ],
            base - 2
        ),
        "Bevy's own run"
    );
    let mut app = pressing_game(None::<fn(On<Pressed>)>);
    let base = observers(&mut app);
    let loaded = load(&mut app, OBSERVE_ONE);
    assert!(
        matches!(loaded.last(), Some(ModReport::Loaded { .. })),
        "{loaded:?}"
    );
    assert_eq!(observers(&mut app), base + 2);
    assert_eq!(press_each(&mut app), (expected.0, base));
    assert!(failures(&mut app).is_empty());
}

/// Unloading a mod removes the observers it added to entities that are
/// still there; reloading it removes the old ones before its `Startup`
/// adds new ones.
#[test]
fn unloading_or_reloading_a_mod_removes_its_entity_observers() {
    let mut app = pressing_game(None::<fn(On<Pressed>)>);
    let base = observers(&mut app);
    load(&mut app, OBSERVE_ONE);
    assert_eq!(observers(&mut app), base + 2);
    // The old mod's observed entity, still there after the reload.
    let mut q = app.world_mut().query::<(Entity, &Health)>();
    let first = q.iter(app.world()).find(|(_, h)| h.hp == 10.0).unwrap().0;
    load(
        &mut app,
        &OBSERVE_ONE.replace("+= pressed.times", "+= 2 * pressed.times"),
    );
    assert_eq!(observers(&mut app), base + 2, "the new mod's only");
    app.world_mut().commands().trigger(Pressed {
        entity: first,
        by: first,
        times: 1,
    });
    app.update();
    assert_eq!(
        app.world().resource::<Tally>().n,
        0,
        "the old entity's observer is gone"
    );
    unload(&mut app, "events.ox");
    assert_eq!(observers(&mut app), base);
    assert!(failures(&mut app).is_empty());
}

/// Observing one entity takes an event about an entity (Rust's
/// `observe` needs an `EntityEvent`): the game's plain event, or a mod's
/// own, is reported, and nothing is observed.
#[test]
fn observing_an_entity_for_an_event_not_about_one_is_reported() {
    for (event, observer) in [
        ("", "fn on_it(damage: On<Damage>) {}"),
        (
            "#[derive(Event)] struct Ping { n: u32 }",
            "fn on_it(ping: On<Ping>) {}",
        ),
    ] {
        let mut app = game();
        app.insert_resource(ModFailurePolicy::Always(FailureAction::DisableSystem));
        let base = observers(&mut app);
        let mut seen = load(
            &mut app,
            &format!(
                r#"
{event}
{observer}

fn setup(mut commands: Commands) {{
    commands.spawn(Health {{ hp: 1.0, hits: 0 }}).observe(on_it);
}}

pub fn plugin(app: &mut App) {{
    app.add_systems(Startup, setup);
}}
"#
            ),
        );
        seen.extend(reports(&mut app));
        let failed = failed(seen);
        assert_eq!(failed.len(), 1, "{failed:?}");
        assert!(
            failed[0].error.contains("isn't about an entity"),
            "{failed:?}"
        );
        assert_eq!(observers(&mut app), base);
    }
}

/// Loads `source` with failures reported and the failing system
/// disabled; the failures while it loaded.
fn load_failing(app: &mut App, source: &str) -> Vec<ModFailure> {
    app.insert_resource(ModFailurePolicy::Always(FailureAction::DisableSystem));
    let mut seen = load(app, source);
    seen.extend(reports(app));
    failed(seen)
}

/// Observes one new entity `n` times in one call, after spawning a
/// marker before it: how many observers one entity may have.
fn observe_n_times(n: u32) -> String {
    format!(
        r#"
fn on_pressed(_pressed: On<Pressed>, mut tally: ResMut<Tally>) {{
    tally.n += 1;
}}

fn setup(mut commands: Commands) {{
    commands.spawn(Health {{ hp: 99.0, hits: 0 }});
    let e = commands.spawn(Health {{ hp: 1.0, hits: 0 }}).id();
    for _ in 0..{n} {{
        commands.entity(e).observe(on_pressed);
    }}
}}

pub fn plugin(app: &mut App) {{
    app.add_systems(Startup, setup);
}}
"#
    )
}

fn healths(app: &mut App) -> usize {
    let mut q = app.world_mut().query::<&Health>();
    q.iter(app.world()).count()
}

/// Observing one entity twice adds two observers, as in Bevy, up to
/// `MAX_OBSERVERS_PER_ENTITY` (64) of a mod's on one entity; a call that
/// would go past it fails with none of its commands applied, as the
/// other limits do.
#[test]
fn a_mods_observers_of_one_entity_are_limited() {
    let mut app = pressing_game(None::<fn(On<Pressed>)>);
    let base = observers(&mut app);
    let failed = load_failing(&mut app, &observe_n_times(64));
    assert!(failed.is_empty(), "{failed:?}");
    assert_eq!(observers(&mut app), base + 64);
    let mut q = app.world_mut().query::<(Entity, &Health)>();
    let e = q.iter(app.world()).find(|(_, h)| h.hp == 1.0).unwrap().0;
    app.world_mut().commands().trigger(Pressed {
        entity: e,
        by: e,
        times: 1,
    });
    app.update();
    assert_eq!(app.world().resource::<Tally>().n, 64, "each runs once");

    let mut app = pressing_game(None::<fn(On<Pressed>)>);
    let base = observers(&mut app);
    let failed = load_failing(&mut app, &observe_n_times(65));
    assert_eq!(failed.len(), 1, "{failed:?}");
    assert!(
        failed[0]
            .error
            .contains("more than 64 observers on one entity"),
        "{failed:?}"
    );
    assert_eq!(observers(&mut app), base, "none added");
    assert_eq!(healths(&mut app), 0, "nothing of the call applied");
}

/// A mod's observers of entities, all together, are limited too
/// (`MAX_ENTITY_OBSERVERS`, 10,000): a call past the limit fails with
/// nothing applied; observers despawned with their entities free room.
#[test]
fn a_mods_entity_observers_are_limited_and_despawning_frees_room() {
    let mut app = pressing_game(None::<fn(On<Pressed>)>);
    let base = observers(&mut app);
    let failed = load_failing(
        &mut app,
        r#"
fn on_pressed(_pressed: On<Pressed>) {}

fn fill(mut commands: Commands, mut tally: ResMut<Tally>) {
    if tally.n < 100 || tally.n >= 110 {
        return;
    }
    tally.n += 1;
    for _ in 0..20 {
        let e = commands.spawn(Health { hp: 1.0, hits: 0 }).id();
        for _ in 0..50 {
            commands.entity(e).observe(on_pressed);
        }
    }
}

fn more(mut commands: Commands, mut tally: ResMut<Tally>) {
    if tally.n == 1 {
        tally.n += 1;
        commands.spawn(Health { hp: 2.0, hits: 0 }).observe(on_pressed);
    }
}

fn again(mut commands: Commands, mut tally: ResMut<Tally>) {
    if tally.n == 3 {
        tally.n += 1;
        commands.spawn(Health { hp: 2.0, hits: 0 }).observe(on_pressed);
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Update, (fill, more, again));
}
"#,
    );
    assert!(failed.is_empty(), "{failed:?}");
    // Filled over ten frames (each call's fuel is limited).
    app.world_mut().resource_mut::<Tally>().n = 100;
    for _ in 0..10 {
        app.update();
    }
    assert!(failures(&mut app).is_empty());
    assert_eq!(observers(&mut app), base + 10_000);
    let run = |app: &mut App, n: u32| {
        app.world_mut().resource_mut::<Tally>().n = n;
        app.update();
        (
            app.world().resource::<Tally>().n,
            healths(app),
            observers(app),
            failures(app),
        )
    };
    let (tally, n, observing, failed) = run(&mut app, 1);
    assert_eq!(failed.len(), 1, "{failed:?}");
    assert!(
        failed[0]
            .error
            .contains("more than 10000 observers of entities at once"),
        "{failed:?}"
    );
    assert_eq!(
        (tally, n, observing),
        (1, 200, base + 10_000),
        "nothing applied"
    );
    // An observed entity despawned: its 50 observers go, and their room
    // with them.
    let mut q = app.world_mut().query::<(Entity, &Health)>();
    let e = q.iter(app.world()).next().unwrap().0;
    app.world_mut().despawn(e);
    assert_eq!(observers(&mut app), base + 9_950);
    let (tally, n, observing, failed) = run(&mut app, 3);
    assert!(failed.is_empty(), "{failed:?}");
    assert_eq!((tally, n, observing), (4, 200, base + 9_951));
}

/// The game's event about an entity that goes up its `ChildOf`s
/// (`#[entity_event(propagate, auto_propagate)]`).
#[derive(EntityEvent, Reflect, Clone)]
#[entity_event(propagate, auto_propagate)]
struct Poke {
    entity: Entity,
    n: u32,
}

/// A parent (`hp` 1) and its child (`hp` 2), spawned by the game.
fn family_game() -> (App, Entity, Entity) {
    let mut app = game_with(|app| {
        app.expose_event_to_mods::<Poke>();
    });
    let parent = app.world_mut().spawn(Health { hp: 1.0, hits: 0 }).id();
    let child = app
        .world_mut()
        .spawn((Health { hp: 2.0, hits: 0 }, ChildOf(parent)))
        .id();
    (app, parent, child)
}

/// What [`OBSERVE_PARENT`] does, in Rust.
mod observe_parent_in_rust {
    use super::*;

    pub fn setup(mut commands: Commands, q: Query<(Entity, &Health)>) {
        for (e, h) in &q {
            if h.hp == 1.0 {
                commands.entity(e).observe(on_poke);
            }
        }
    }

    pub fn on_poke(poke: On<Poke>, mut q: Query<(Entity, &mut Health)>, mut tally: ResMut<Tally>) {
        tally.n += poke.n;
        for (e, mut h) in &mut q {
            if e == poke.entity {
                h.hits += 1;
            }
        }
    }
}

const OBSERVE_PARENT: &str = r#"
fn setup(mut commands: Commands, q: Query<(Entity, &Health)>) {
    for (e, h) in &q {
        if h.hp == 1.0 {
            commands.entity(e).observe(on_poke);
        }
    }
}

fn on_poke(poke: On<Poke>, mut q: Query<(Entity, &mut Health)>, mut tally: ResMut<Tally>) {
    tally.n += poke.n;
    for (e, mut h) in &mut q {
        if e == poke.entity {
            h.hits += 1;
        }
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, setup);
}
"#;

/// Pokes the child, then the parent; the tally and each one's hits.
fn poke_family(app: &mut App, parent: Entity, child: Entity) -> (u32, u32, u32) {
    for (e, n) in [(child, 1), (parent, 10)] {
        app.world_mut().commands().trigger(Poke { entity: e, n });
        app.update();
    }
    let hits = |e| app.world().get::<Health>(e).unwrap().hits;
    (app.world().resource::<Tally>().n, hits(parent), hits(child))
}

/// A mod's observer of a parent runs for an event that propagates up
/// from its child, the event's entity then the parent, as in Rust.
#[test]
fn a_mods_observer_of_a_parent_runs_for_its_childs_propagating_event() {
    let (mut rust, parent, child) = family_game();
    rust.add_systems(bevy_app::Startup, observe_parent_in_rust::setup);
    rust.update();
    let expected = poke_family(&mut rust, parent, child);
    assert_eq!(expected, (11, 2, 0), "Bevy's own run");
    let (mut app, parent, child) = family_game();
    let loaded = load(&mut app, OBSERVE_PARENT);
    assert!(
        matches!(loaded.last(), Some(ModReport::Loaded { .. })),
        "{loaded:?}"
    );
    assert_eq!(poke_family(&mut app, parent, child), expected);
    assert!(failures(&mut app).is_empty());
}

/// What [`OBSERVE_DESPAWN`] does, in Rust: observes `Despawn<Health>` of
/// one entity it spawns, and of one it despawns in the same go.
mod observe_despawn_in_rust {
    use super::*;

    pub fn setup(mut commands: Commands) {
        commands
            .spawn(Health { hp: 1.0, hits: 0 })
            .observe(on_despawn);
        commands.spawn(Health { hp: 2.0, hits: 0 });
        let e = commands.spawn(Health { hp: 3.0, hits: 0 }).id();
        commands.entity(e).observe(on_gone);
        commands.entity(e).despawn();
    }

    pub fn on_despawn(_despawn: On<Despawn<Health>>, mut tally: ResMut<Tally>) {
        tally.n += 1;
    }

    pub fn on_gone(_despawn: On<Despawn<Health>>, mut tally: ResMut<Tally>) {
        tally.n += 100;
    }
}

const OBSERVE_DESPAWN: &str = r#"
fn setup(mut commands: Commands) {
    commands.spawn(Health { hp: 1.0, hits: 0 }).observe(on_despawn);
    commands.spawn(Health { hp: 2.0, hits: 0 });
    let e = commands.spawn(Health { hp: 3.0, hits: 0 }).id();
    commands.entity(e).observe(on_gone);
    commands.entity(e).despawn();
}

fn on_despawn(_despawn: On<Despawn<Health>>, mut tally: ResMut<Tally>) {
    tally.n += 1;
}

fn on_gone(_despawn: On<Despawn<Health>>, mut tally: ResMut<Tally>) {
    tally.n += 100;
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, setup);
}
"#;

/// The tally after startup, then after despawning each `Health` entity
/// left, by `hp`; and the observers left over the base.
fn despawn_each(app: &mut App, base: usize) -> (Vec<u32>, usize) {
    let mut tallies = vec![app.world().resource::<Tally>().n];
    let mut q = app.world_mut().query::<(Entity, &Health)>();
    let mut es: Vec<(f32, Entity)> = q.iter(app.world()).map(|(e, h)| (h.hp, e)).collect();
    es.sort_by(|a, b| a.0.total_cmp(&b.0));
    for (_, e) in es {
        app.world_mut().despawn(e);
        app.update();
        tallies.push(app.world().resource::<Tally>().n);
    }
    (tallies, observers(app) - base)
}

/// `On<Despawn<C>>` of an observed entity runs when it's despawned, also
/// when the call that observes it despawns it, and its observer goes with
/// it, as in Rust.
#[test]
fn a_mods_observer_of_one_entity_sees_its_despawn() {
    let mut rust = game();
    let base = observers(&mut rust);
    rust.add_systems(bevy_app::Startup, observe_despawn_in_rust::setup);
    rust.update();
    let expected = despawn_each(&mut rust, base);
    assert_eq!(expected, (vec![100, 101, 101], 0), "Bevy's own run");
    let mut app = game();
    let base = observers(&mut app);
    let loaded = load(&mut app, OBSERVE_DESPAWN);
    assert!(
        matches!(loaded.last(), Some(ModReport::Loaded { .. })),
        "{loaded:?}"
    );
    assert_eq!(despawn_each(&mut app, base), expected);
    assert!(failures(&mut app).is_empty());
}

/// A game component not given to mods (named in the bindings, not
/// reflected as a component).
#[derive(Component)]
struct Secret;

/// Observing an entity for a lifecycle event of a component the game
/// keeps from mods is refused, and nothing is observed.
#[test]
fn observing_an_entity_for_a_hidden_components_lifecycle_is_refused() {
    let mut app = game();
    {
        let mut bindings = app.world_mut().resource_mut::<oxeon::OxeonBindings>();
        bindings
            .components
            .insert("Secret".to_owned(), std::any::TypeId::of::<Secret>());
        bindings
            .prelude
            .push_str("#[derive(Component)]\npub struct Secret {\n    pub n: u32,\n}\n");
    }
    let base = observers(&mut app);
    let failed = load_failing(
        &mut app,
        r#"
fn on_secret(_add: On<Add<Secret>>, mut tally: ResMut<Tally>) {
    tally.n += 1;
}

fn setup(mut commands: Commands) {
    commands.spawn(Health { hp: 1.0, hits: 0 }).observe(on_secret);
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, setup);
}
"#,
    );
    assert_eq!(failed.len(), 1, "{failed:?}");
    assert!(
        failed[0]
            .error
            .contains("`Secret` isn't reflected as a component"),
        "{failed:?}"
    );
    assert_eq!(observers(&mut app), base);
    let mut q = app.world_mut().query_filtered::<Entity, With<Health>>();
    let es: Vec<Entity> = q.iter(app.world()).collect();
    for e in es {
        app.world_mut().entity_mut(e).insert(Secret);
    }
    app.update();
    assert_eq!(app.world().resource::<Tally>().n, 0);
}

/// A made-up entity (`Entity::PLACEHOLDER`) or one despawned since (an
/// event's) given to `observe` adds no observer, and nothing panics.
#[test]
fn observing_a_made_up_or_despawned_entity_adds_nothing() {
    let mut app = pressing_game(None::<fn(On<Pressed>)>);
    let loaded = load(
        &mut app,
        r#"
fn on_pressed(pressed: On<Pressed>, mut commands: Commands) {
    commands.entity(pressed.by).observe(on_other);
    commands.entity(Entity::PLACEHOLDER).observe(on_other);
}

fn on_other(_pressed: On<Pressed>, mut tally: ResMut<Tally>) {
    tally.n += 1;
}

pub fn plugin(app: &mut App) {
    app.add_observer(on_pressed);
}
"#,
    );
    assert!(
        matches!(loaded.last(), Some(ModReport::Loaded { .. })),
        "{loaded:?}"
    );
    let base = observers(&mut app);
    let target = app.world_mut().spawn(Health::default()).id();
    let gone = app.world_mut().spawn_empty().id();
    app.world_mut().despawn(gone);
    app.world_mut().commands().trigger(Pressed {
        entity: target,
        by: gone,
        times: 1,
    });
    app.update();
    assert_eq!(observers(&mut app), base);
    assert!(failures(&mut app).is_empty());
    assert_eq!(app.world().resource::<Tally>().n, 0);
}

/// A mod the failure policy disabled: its observers of entities stop
/// running.
#[test]
fn a_disabled_mods_entity_observers_stop() {
    let mut app = pressing_game(None::<fn(On<Pressed>)>);
    app.insert_resource(ModFailurePolicy::Always(FailureAction::DisableMod));
    let loaded = load(
        &mut app,
        &OBSERVE_ONE.replace(
            "pub fn plugin(app: &mut App) {",
            "fn fail(tally: Res<Tally>) {
    if tally.n == 7 {
        panic!(\"seven\");
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Update, fail);",
        ),
    );
    assert!(
        matches!(loaded.last(), Some(ModReport::Loaded { .. })),
        "{loaded:?}"
    );
    let mut q = app.world_mut().query::<(Entity, &Health)>();
    let first = q.iter(app.world()).find(|(_, h)| h.hp == 10.0).unwrap().0;
    let press = |app: &mut App| {
        app.world_mut().commands().trigger(Pressed {
            entity: first,
            by: first,
            times: 7,
        });
        app.update();
        app.world().resource::<Tally>().n
    };
    assert_eq!(press(&mut app), 7);
    app.update();
    let failed = failures(&mut app);
    assert_eq!(failed.len(), 1, "{failed:?}");
    assert_eq!(press(&mut app), 7, "the disabled mod's observer didn't run");
}

/// Two mods observe one entity; one reloads: its old observers go, its
/// new ones and the other mod's run.
#[test]
fn reloading_one_of_two_mods_keeps_the_others_entity_observers() {
    let source = |n: u32| {
        format!(
            r#"
fn setup(mut commands: Commands, q: Query<(Entity, &Health)>) {{
    for (e, _) in &q {{
        commands.entity(e).observe(on_pressed);
    }}
}}

fn on_pressed(_pressed: On<Pressed>, mut tally: ResMut<Tally>) {{
    tally.n += {n};
}}

pub fn plugin(app: &mut App) {{
    app.add_systems(Startup, setup);
}}
"#
        )
    };
    let mut app = pressing_game(None::<fn(On<Pressed>)>);
    let e = app.world_mut().spawn(Health::default()).id();
    let base = observers(&mut app);
    load_as(&mut app, "a.ox", &source(1));
    load_as(&mut app, "b.ox", &source(10));
    assert_eq!(observers(&mut app), base + 2);
    load_as(&mut app, "a.ox", &source(100));
    assert_eq!(observers(&mut app), base + 2);
    app.world_mut().commands().trigger(Pressed {
        entity: e,
        by: e,
        times: 1,
    });
    app.update();
    assert_eq!(app.world().resource::<Tally>().n, 110);
    assert!(failures(&mut app).is_empty());
}

/// What [`OBSERVE_CLOSURE`] does, in Rust: observes the first of two
/// entities it spawns with closures, one keeping a count of its own
/// (moved in, changed by each event), one capturing nothing.
mod observe_closure_in_rust {
    use super::*;

    pub fn setup(mut commands: Commands) {
        let mut presses = 0u32;
        let step = 1000u32;
        commands
            .spawn(Health { hp: 10.0, hits: 0 })
            .observe(
                move |pressed: On<Pressed>,
                      mut q: Query<(Entity, &mut Health)>,
                      mut tally: ResMut<Tally>| {
                    presses += pressed.times;
                    tally.n += step + presses;
                    for (e, mut h) in &mut q {
                        if e == pressed.entity {
                            h.hits = presses;
                        }
                    }
                },
            )
            .observe(|_remove: On<Remove<Health>>, mut tally: ResMut<Tally>| {
                tally.n += 1_000_000;
            });
        // The closure has its own copy.
        presses += 5;
        commands.spawn(Health {
            hp: 20.0,
            hits: presses,
        });
    }
}

const OBSERVE_CLOSURE: &str = r#"
fn setup(mut commands: Commands) {
    let mut presses = 0u32;
    let step = 1000u32;
    commands
        .spawn(Health { hp: 10.0, hits: 0 })
        .observe(
            move |pressed: On<Pressed>,
                  mut q: Query<(Entity, &mut Health)>,
                  mut tally: ResMut<Tally>| {
                presses += pressed.times;
                tally.n += step + presses;
                for (e, mut h) in &mut q {
                    if e == pressed.entity {
                        h.hits = presses;
                    }
                }
            },
        )
        .observe(|_remove: On<Remove<Health>>, mut tally: ResMut<Tally>| {
            tally.n += 1_000_000;
        });
    // The closure has its own copy.
    presses += 5;
    commands.spawn(Health { hp: 20.0, hits: presses });
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, setup);
}
"#;

/// A closure as an entity's observer: what it captures (moved in, as
/// Rust's `'static` observers do) is its own, kept between events and
/// changed by them, and goes when its entity despawns, as in Rust.
#[test]
fn a_mods_closure_observer_keeps_its_captures_as_rusts_does() {
    let mut rust = pressing_game(None::<fn(On<Pressed>)>);
    rust.add_systems(bevy_app::Startup, observe_closure_in_rust::setup);
    rust.update();
    let base = observers(&mut rust);
    let expected = press_each(&mut rust);
    assert_eq!(
        expected,
        (
            vec![
                (1001, vec![1, 5]),
                (1001, vec![1, 5]),
                (1_001_001, vec![0, 0]),
                (1_002_102, vec![0, 0]),
                (1_002_102, vec![0, 0]),
            ],
            base - 2
        ),
        "Bevy's own run"
    );
    let mut app = pressing_game(None::<fn(On<Pressed>)>);
    let base = observers(&mut app);
    let loaded = load(&mut app, OBSERVE_CLOSURE);
    assert!(
        matches!(loaded.last(), Some(ModReport::Loaded { .. })),
        "{loaded:?}"
    );
    assert_eq!(observers(&mut app), base + 2);
    assert_eq!(press_each(&mut app), (expected.0, base));
    assert!(failures(&mut app).is_empty());
}

/// What [`OBSERVE_COLLECTIONS`] does, in Rust: two entities observed
/// by closures each keeping maps, sets, a deque and cells of their own.
mod observe_collections_in_rust {
    use super::*;
    use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

    pub fn setup(mut commands: Commands) {
        for hp in [10.0f32, 20.0] {
            let mut counts: HashMap<String, Vec<u32>> = HashMap::new();
            let mut recent: VecDeque<u32> = VecDeque::new();
            let mut sorted: BTreeMap<u32, String> = BTreeMap::new();
            let mut seen: HashSet<u32> = HashSet::new();
            let mut log: Vec<u32> = Vec::new();
            let mut calls = 0u32;
            commands.spawn(Health { hp, hits: 0 }).observe(
                move |pressed: On<Pressed>, mut tally: ResMut<Tally>| {
                    calls += 1;
                    for k in 0..pressed.times {
                        counts.entry(format!("k{}", k % 40)).or_default().push(k);
                        seen.insert(k % 50);
                    }
                    recent.push_back(pressed.times);
                    if recent.len() > 2 {
                        recent.pop_front();
                    }
                    sorted.insert(pressed.times, format!("t{}", pressed.times));
                    log.push(calls);
                    let mut entries = 0u32;
                    for v in counts.values() {
                        entries += v.len() as u32;
                    }
                    let mut queued = 0u32;
                    for t in recent.iter() {
                        queued += *t;
                    }
                    let mut named = 0u32;
                    for (t, name) in sorted.iter() {
                        named += *t * name.len() as u32;
                    }
                    tally.n += calls
                        + 10 * counts.len() as u32
                        + 1000 * entries
                        + 7 * queued
                        + 3 * named
                        + 100_000 * seen.len() as u32
                        + 11 * log.len() as u32;
                },
            );
        }
    }
}

const OBSERVE_COLLECTIONS: &str = r#"
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

fn setup(mut commands: Commands) {
    for hp in [10.0f32, 20.0] {
        let mut counts: HashMap<String, Vec<u32>> = HashMap::new();
        let mut recent: VecDeque<u32> = VecDeque::new();
        let mut sorted: BTreeMap<u32, String> = BTreeMap::new();
        let mut seen: HashSet<u32> = HashSet::new();
        let mut log: Vec<u32> = Vec::new();
        let mut calls = 0u32;
        commands.spawn(Health { hp, hits: 0 }).observe(
            move |pressed: On<Pressed>, mut tally: ResMut<Tally>| {
                calls += 1;
                for k in 0..pressed.times {
                    counts.entry(format!("k{}", k % 40)).or_insert(Vec::new()).push(k);
                    seen.insert(k % 50);
                }
                recent.push_back(pressed.times);
                if recent.len() > 2 {
                    recent.pop_front();
                }
                sorted.insert(pressed.times, format!("t{}", pressed.times));
                log.push(calls);
                let mut entries = 0u32;
                for v in counts.values() {
                    entries += v.len() as u32;
                }
                let mut queued = 0u32;
                for t in recent.iter() {
                    queued += *t;
                }
                let mut named = 0u32;
                for (t, name) in sorted.iter() {
                    named += *t * name.len() as u32;
                }
                tally.n += calls
                    + 10 * counts.len() as u32
                    + 1000 * entries
                    + 7 * queued
                    + 3 * named
                    + 100_000 * seen.len() as u32
                    + 11 * log.len() as u32;
            },
        );
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, setup);
}
"#;

/// A closure observer capturing the library's collections keeps them between events, each observer its own, as in Rust: maps
/// growing past their first slots, `String`s and `Vec`s inside them.
#[test]
fn a_mods_closure_observer_keeps_collections_as_rusts_does() {
    let mut rust = pressing_game(None::<fn(On<Pressed>)>);
    rust.add_systems(bevy_app::Startup, observe_collections_in_rust::setup);
    rust.update();
    let expected = press_each(&mut rust);
    let mut app = pressing_game(None::<fn(On<Pressed>)>);
    let loaded = load(&mut app, OBSERVE_COLLECTIONS);
    assert!(
        matches!(loaded.last(), Some(ModReport::Loaded { .. })),
        "{loaded:?}"
    );
    assert_eq!(press_each(&mut app), expected);
    assert!(failures(&mut app).is_empty());
}

static RUST_ARC_DROPS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// [`OBSERVE_ARCS`], in Rust.
mod observe_arcs_in_rust {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::{Arc, Mutex};

    pub struct Loud(pub u32);

    impl Drop for Loud {
        fn drop(&mut self) {
            RUST_ARC_DROPS
                .lock()
                .unwrap()
                .push(format!("drop {}", self.0));
        }
    }

    pub fn setup(mut commands: Commands) {
        let shared = Arc::new(Mutex::new(0u32));
        let seen = Arc::new(AtomicU32::new(0));
        let loud = Arc::new(Loud(7));
        for hp in [10.0f32, 20.0] {
            let (shared, seen, loud) = (shared.clone(), seen.clone(), loud.clone());
            commands.spawn(Health { hp, hits: 0 }).observe(
                move |pressed: On<Pressed>, mut tally: ResMut<Tally>| {
                    let mut n = shared.lock().unwrap();
                    *n += pressed.times;
                    let calls = seen.fetch_add(1, Ordering::SeqCst) + 1;
                    tally.n = *n * 1000
                        + calls * 10
                        + Arc::strong_count(&shared) as u32
                        + 100 * loud.0
                        + 1_000_000 * Arc::strong_count(&loud) as u32;
                },
            );
        }
    }
}

const OBSERVE_ARCS: &str = r#"
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

struct Loud(u32);

impl Drop for Loud {
    fn drop(&mut self) {
        info!("drop {}", self.0);
    }
}

fn setup(mut commands: Commands) {
    let shared = Arc::new(Mutex::new(0u32));
    let seen = Arc::new(AtomicU32::new(0));
    let loud = Arc::new(Loud(7));
    for hp in [10.0f32, 20.0] {
        let (shared, seen, loud) = (shared.clone(), seen.clone(), loud.clone());
        commands.spawn(Health { hp, hits: 0 }).observe(move |pressed: On<Pressed>, mut tally: ResMut<Tally>| {
            let mut n = shared.lock().unwrap();
            *n += pressed.times;
            let calls = seen.fetch_add(1, Ordering::SeqCst) + 1;
            tally.n = *n * 1000 + calls * 10 + Arc::strong_count(&shared) as u32 + 100 * loud.0 + 1_000_000 * Arc::strong_count(&loud) as u32;
        });
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, setup);
}
"#;

/// Closure observers holding clones of one `Arc` share its value across
/// frames, as in Rust: a write through a `Mutex` or an atomic in one is
/// seen by the other, `Arc::strong_count` counts both, and the value is
/// dropped once, as the last observer goes with its entity.
#[test]
fn closure_observers_share_an_arc_as_rusts_do() {
    let mut rust = pressing_game(None::<fn(On<Pressed>)>);
    rust.add_systems(bevy_app::Startup, observe_arcs_in_rust::setup);
    rust.update();
    let expected = press_each(&mut rust);
    let dropped = std::mem::take(&mut *RUST_ARC_DROPS.lock().unwrap());
    assert_eq!(dropped, ["drop 7"]);
    let mut app = pressing_game(None::<fn(On<Pressed>)>);
    let loaded = load(&mut app, OBSERVE_ARCS);
    assert!(
        matches!(loaded.last(), Some(ModReport::Loaded { .. })),
        "{loaded:?}"
    );
    assert_eq!(press_each(&mut app), expected);
    assert!(failures(&mut app).is_empty());
    assert_eq!(logs(&mut app), dropped);
    unload(&mut app, "events.ox");
    assert!(logs(&mut app).is_empty(), "dropped once");
}

/// [`OBSERVE_WEAKS`], in Rust.
mod observe_weaks_in_rust {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::{Arc, Weak};

    pub struct Loud(pub u32, pub Arc<AtomicU32>);

    impl Drop for Loud {
        fn drop(&mut self) {
            self.1.fetch_add(1, Ordering::SeqCst);
        }
    }

    pub fn setup(mut commands: Commands) {
        let drops = Arc::new(AtomicU32::new(0));
        let loud = Arc::new(Loud(7, drops.clone()));
        let weak = Arc::downgrade(&loud);
        let never: Weak<Loud> = Weak::new();
        commands.spawn(Health { hp: 10.0, hits: 0 }).observe(
            move |pressed: On<Pressed>, mut tally: ResMut<Tally>| {
                let up = weak
                    .upgrade()
                    .map_or(0, |l| l.0 + 10 * Arc::strong_count(&l) as u32);
                let nothing = never.upgrade().map_or(0, |l| l.0)
                    + never.strong_count() as u32
                    + never.weak_count() as u32;
                tally.n = pressed.times * 100_000
                    + up * 1000
                    + 100 * weak.strong_count() as u32
                    + 10 * weak.weak_count() as u32
                    + nothing
                    + drops.load(Ordering::SeqCst);
            },
        );
        let mut keep = Some(loud);
        commands.spawn(Health { hp: 20.0, hits: 0 }).observe(
            move |pressed: On<Pressed>, mut tally: ResMut<Tally>| {
                tally.n = pressed.times * 100_000
                    + keep.as_ref().map_or(0, |l| {
                        10 * Arc::strong_count(l) as u32 + Arc::weak_count(l) as u32
                    });
                keep = None;
            },
        );
    }
}

const OBSERVE_WEAKS: &str = r#"
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Weak};

struct Loud(u32, Arc<AtomicU32>);

impl Drop for Loud {
    fn drop(&mut self) {
        self.1.fetch_add(1, Ordering::SeqCst);
    }
}

fn setup(mut commands: Commands) {
    let drops = Arc::new(AtomicU32::new(0));
    let loud = Arc::new(Loud(7, drops.clone()));
    let weak = Arc::downgrade(&loud);
    let never: Weak<Loud> = Weak::new();
    commands.spawn(Health { hp: 10.0, hits: 0 }).observe(move |pressed: On<Pressed>, mut tally: ResMut<Tally>| {
        let up = weak.upgrade().map_or(0, |l| l.0 + 10 * Arc::strong_count(&l) as u32);
        let nothing = never.upgrade().map_or(0, |l| l.0) + never.strong_count() as u32 + never.weak_count() as u32;
        tally.n = pressed.times * 100_000 + up * 1000 + 100 * weak.strong_count() as u32 + 10 * weak.weak_count() as u32 + nothing + drops.load(Ordering::SeqCst);
    });
    let mut keep = Some(loud);
    commands.spawn(Health { hp: 20.0, hits: 0 }).observe(move |pressed: On<Pressed>, mut tally: ResMut<Tally>| {
        tally.n = pressed.times * 100_000 + keep.as_ref().map_or(0, |l| 10 * Arc::strong_count(l) as u32 + Arc::weak_count(l) as u32);
        keep = None;
    });
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, setup);
}
"#;

/// A closure observer holding a `std::sync::Weak` of an `Arc` another
/// observer holds, as in Rust: `upgrade` gives the value while that
/// observer keeps its `Arc`, `None` once it dropped it (its `Drop`
/// running once, counted in an `Arc` the value holds), `strong_count`
/// and `weak_count` count as Rust's do, and a `Weak::new()` points to
/// nothing.
#[test]
fn closure_observers_hold_weaks_as_rusts_do() {
    let mut rust = pressing_game(None::<fn(On<Pressed>)>);
    rust.add_systems(bevy_app::Startup, observe_weaks_in_rust::setup);
    rust.update();
    let expected = press_each(&mut rust);
    assert_eq!(
        expected.0.iter().map(|s| s.0).collect::<Vec<_>>(),
        [127_110, 1_000_011, 1_000_011, 10_000_001, 10_000_001]
    );
    let mut app = pressing_game(None::<fn(On<Pressed>)>);
    let loaded = load(&mut app, OBSERVE_WEAKS);
    assert!(
        matches!(loaded.last(), Some(ModReport::Loaded { .. })),
        "{loaded:?}"
    );
    assert_eq!(press_each(&mut app), expected);
    assert!(failures(&mut app).is_empty());
    unload(&mut app, "events.ox");
    assert!(failures(&mut app).is_empty());
}

/// Observers are systems to Bevy, which refuses conflicting parameters
/// in one when it starts it (error[B0001]/[B0002], a panic): a global
/// observer, an entity's and a closure taking two that conflict aren't
/// compiled, with a note each, and the game runs on when the event fires.
#[test]
fn observers_with_conflicting_params_are_refused() {
    let mut app = pressing_game(None::<fn(On<Pressed>)>);
    let seen = load(
        &mut app,
        r#"
fn all(_p: On<Pressed>, a: ResMut<Tally>, b: Res<Tally>) {}
fn one(_p: On<Pressed>, a: Query<&mut Health>, b: Query<&Health>) {}

fn setup(mut commands: Commands) {
    let e = commands.spawn(Health { hp: 1.0, hits: 0 }).id();
    commands.entity(e).observe(one);
    commands.entity(e).observe(move |_p: On<Pressed>, a: Query<&mut Health>, b: Query<&mut Health>| {});
}

pub fn plugin(app: &mut App) {
    app.add_observer(all).add_systems(Startup, setup);
}
"#,
    );
    let text = format!("{seen:?}");
    let refused = |a: &str, b: &str, code: &str, data: &str| {
        format!(
            "takes `{a}` and `{b}`, which Bevy refuses together (error[{code}], a panic when the system starts): `{b}` uses {data} in a way that conflicts with `{a}`"
        )
    };
    for note in [
        format!(
            "`all` isn't compiled to WebAssembly yet: it {}",
            refused("a", "b", "B0002", "the resource `Tally`")
        ),
        format!(
            "`one` isn't compiled to WebAssembly yet: it {}",
            refused("a", "b", "B0001", "`Health`")
        ),
        refused("a", "b", "B0001", "`Health`"),
    ] {
        assert!(text.contains(&note), "{note}\n{text}");
    }
    assert!(text.contains("Loaded"), "{text}");
    // The event fires; nothing reaches Bevy to panic.
    let e = app.world_mut().spawn(Health { hp: 1.0, hits: 0 }).id();
    app.world_mut().commands().trigger(Pressed {
        entity: e,
        by: e,
        times: 1,
    });
    app.update();
    app.update();
}

/// Each closure observing an entity gets a copy of the captures of its
/// own, from the closure value at the `observe`: two entities observed
/// by one closure expression count apart, as in Rust.
#[test]
fn each_closure_observer_has_its_own_captures() {
    let mut app = pressing_game(None::<fn(On<Pressed>)>);
    let loaded = load(
        &mut app,
        r#"
fn setup(mut commands: Commands) {
    for i in 1..3u32 {
        let mut seen = 0u32;
        let e = commands.spawn(Health { hp: i as f32, hits: 0 }).id();
        commands.entity(e).observe(move |p: On<Pressed>, mut tally: ResMut<Tally>| {
            seen += p.times;
            tally.n += seen * i;
        });
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, setup);
}
"#,
    );
    assert!(
        matches!(loaded.last(), Some(ModReport::Loaded { .. })),
        "{loaded:?}"
    );
    let (steps, _) = press_each(&mut app);
    // Presses `hp` 1 once (seen 1, + 1), then `hp` 2 ten times (seen 10,
    // + 20); no `Health` is no matter to them; `hp` 1 a hundred times
    // more (seen 101, + 101).
    let tallies: Vec<u32> = steps.iter().map(|(t, _)| *t).collect();
    assert_eq!(tallies, vec![1, 21, 21, 122, 122]);
    assert!(failures(&mut app).is_empty());
}

/// A closure observing an entity takes `Local`s, one for each observer,
/// as in Bevy: the same counts as with a captured counter, above.
#[test]
fn each_closure_observer_has_its_own_locals() {
    let mut app = pressing_game(None::<fn(On<Pressed>)>);
    let loaded = load(
        &mut app,
        r#"
fn setup(mut commands: Commands) {
    for i in 1..3u32 {
        let e = commands.spawn(Health { hp: i as f32, hits: 0 }).id();
        commands.entity(e).observe(move |p: On<Pressed>, mut seen: Local<u32>, mut tally: ResMut<Tally>| {
            *seen += p.times;
            tally.n += *seen * i;
        });
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, setup);
}
"#,
    );
    assert!(
        matches!(loaded.last(), Some(ModReport::Loaded { .. })),
        "{loaded:?}"
    );
    let (steps, _) = press_each(&mut app);
    let tallies: Vec<u32> = steps.iter().map(|(t, _)| *t).collect();
    assert_eq!(tallies, vec![1, 21, 21, 122, 122]);
    assert!(failures(&mut app).is_empty());
}

/// Observes new entities, each with a closure capturing 4 KiB, as many
/// as the tally says (`fill` up to 1000, `more` past it, 1000 less).
const BIG_CAPTURES: &str = r#"
fn fill(mut commands: Commands, mut tally: ResMut<Tally>) {
    if tally.n == 0 || tally.n >= 1000 {
        return;
    }
    observe(&mut commands, tally.n);
    tally.n = 0;
}

fn more(mut commands: Commands, mut tally: ResMut<Tally>) {
    if tally.n < 1000 {
        return;
    }
    observe(&mut commands, tally.n - 1000);
    tally.n = 0;
}

fn observe(commands: &mut Commands, n: u32) {
    for _ in 0..n {
        let mut big = [0u32; 1024];
        big[0] = 7;
        commands.spawn(Health { hp: 1.0, hits: 0 }).observe(
            move |_p: On<Pressed>, mut q: Query<&mut Health>| {
                let step = big[0];
                big[1] += step;
                for mut h in &mut q {
                    h.hits = big[1];
                }
            },
        );
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Update, (fill, more));
}
"#;

/// What closure observers keep is limited per mod
/// (`MAX_CAPTURE_BYTES`, 1 MiB): a call past it fails with nothing
/// applied; an observer despawned with its entity frees its captures'
/// room, and reloading the mod frees all of it.
#[test]
fn a_mods_closure_observers_captures_are_limited_and_freed() {
    let mut app = pressing_game(None::<fn(On<Pressed>)>);
    let base = observers(&mut app);
    let failed = load_failing(&mut app, BIG_CAPTURES);
    assert!(failed.is_empty(), "{failed:?}");
    let fill = |app: &mut App, n: u32| {
        app.world_mut().resource_mut::<Tally>().n = n;
        app.update();
        (healths(app), observers(app), failures(app))
    };
    // 256 of 4 KiB: 1 MiB, the most.
    let (n, observing, failed) = fill(&mut app, 128);
    assert!(failed.is_empty(), "{failed:?}");
    assert_eq!((n, observing), (128, base + 128));
    let (n, observing, failed) = fill(&mut app, 128);
    assert!(failed.is_empty(), "{failed:?}");
    assert_eq!((n, observing), (256, base + 256));
    let (n, observing, failed) = fill(&mut app, 1001);
    assert_eq!(failed.len(), 1, "{failed:?}");
    assert!(
        failed[0]
            .error
            .contains("more than 1048576 bytes of what closures observing entities capture"),
        "{failed:?}"
    );
    assert_eq!((n, observing), (256, base + 256), "nothing applied");

    // The captures are kept, and changed, between events. (A frame
    // first: the mod's calls stop for the rest of the frame it failed
    // in, which the game's next commands are still part of.)
    app.update();
    let mut q = app.world_mut().query::<(Entity, &Health)>();
    let e = q.iter(app.world()).next().unwrap().0;
    for _ in 0..2 {
        app.world_mut().commands().trigger(Pressed {
            entity: e,
            by: e,
            times: 1,
        });
        app.update();
    }
    assert!(failures(&mut app).is_empty());
    assert_eq!(app.world().get::<Health>(e).unwrap().hits, 14);

    // Despawned: its room is free again.
    app.world_mut().despawn(e);
    assert_eq!(observers(&mut app), base + 255);
    let (n, observing, failed) = fill(&mut app, 1);
    assert!(failed.is_empty(), "{failed:?}");
    assert_eq!((n, observing), (256, base + 256));

    // Reloaded: the old observers go, and their captures' room.
    let failed = load_failing(&mut app, &BIG_CAPTURES.replace("= 7", "= 8"));
    assert!(failed.is_empty(), "{failed:?}");
    assert_eq!(observers(&mut app), base);
    let (n, observing, failed) = fill(&mut app, 256);
    assert!(failed.is_empty(), "{failed:?}");
    assert_eq!((n, observing), (512, base + 256));
}

/// A closure observer that borrows a local of the system (no `move`) is
/// refused, as rustc refuses it (E0373): the observer outlives the call.
#[test]
fn a_closure_observer_borrowing_a_local_is_refused_as_in_rust() {
    let mut app = pressing_game(None::<fn(On<Pressed>)>);
    let seen = load(
        &mut app,
        r#"
fn setup(mut commands: Commands) {
    let mut presses = 0u32;
    commands.spawn(Health { hp: 1.0, hits: 0 }).observe(|p: On<Pressed>| {
        presses += p.times;
    });
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, setup);
}
"#,
    );
    let errors: Vec<&String> = seen
        .iter()
        .flat_map(|r| match r {
            ModReport::CompileFailed { errors, .. } => errors.iter().collect(),
            _ => Vec::new(),
        })
        .collect();
    assert!(
        errors.iter().any(|e| e.contains("error[E0373]: closure may outlive the current function, but it borrows `presses`, which is owned by the current function")),
        "{seen:?}"
    );
}

/// A closure observer capturing a library type whose memory the host
/// can't follow yet (a `HashMap`; `String`, `Vec`, `Box`, `Option` and the
/// mod's own types it can) isn't compiled: the compiler warns, and the
/// host refuses the `observe`, adding nothing.
#[test]
fn a_closure_observer_capturing_a_ref_cell_or_rc_is_refused_as_in_rust() {
    let mut app = pressing_game(None::<fn(On<Pressed>)>);
    let base = observers(&mut app);
    app.insert_resource(ModFailurePolicy::Always(FailureAction::DisableSystem));
    let mut seen = load(
        &mut app,
        r#"
use std::cell::RefCell;
use std::rc::Rc;

fn setup(mut commands: Commands) {
    let names = RefCell::new(vec![1u32]);
    let shared = Rc::new(2u32);
    commands.spawn(Health { hp: 1.0, hits: 0 }).observe(move |_p: On<Pressed>| {
        info!("{}", names.borrow().len());
    });
    let weak = Rc::downgrade(&shared);
    commands.spawn(Health { hp: 2.0, hits: 0 }).observe(move |_p: On<Pressed>| {
        info!("{}", *shared);
    });
    commands.spawn(Health { hp: 3.0, hits: 0 }).observe(move |_p: On<Pressed>| {
        info!("{}", weak.upgrade().is_some());
    });
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, setup);
}
"#,
    );
    let notes: Vec<&String> = seen
        .iter()
        .flat_map(|r| match r {
            ModReport::Loaded { notes, .. } => notes.iter().collect(),
            _ => Vec::new(),
        })
        .collect();
    // As rustc: error[E0277], Bevy's observers being `Send + Sync`.
    for refused in [
        "captures `names`, a `RefCell<Vec<u32>>`: `RefCell<Vec<u32>>` cannot be shared between threads safely (error[E0277] in rustc",
        "captures `shared`, a `Rc<u32>`: `Rc<u32>` cannot be sent between threads safely (error[E0277] in rustc",
        "captures `weak`, a `Weak<u32>`: `Weak<u32>` cannot be sent between threads safely (error[E0277] in rustc",
    ] {
        assert!(
            notes
                .iter()
                .any(|n| n.contains("observes an entity but won't run") && n.contains(refused)),
            "{refused}\n{seen:?}"
        );
    }
    seen.extend(reports(&mut app));
    let failed = failed(seen);
    assert_eq!(failed.len(), 1, "{failed:?}");
    assert_eq!(observers(&mut app), base);
    assert_eq!(healths(&mut app), 0, "nothing of the call applied");
}

/// The mod's own struct with `unsafe impl Send` and `Sync` is both, as in
/// rustc, whatever it holds: one wrapping a `Cell` is kept, its count
/// going on between events. One wrapping an `Rc` is refused for the
/// `Rc`'s sharing (the host would keep a copy apart from its clones), not
/// with an error[E0277] rustc wouldn't give. (The closures call methods,
/// so they capture the whole structs: one naming `hits.n` captures only
/// the `Cell`, and rustc refuses it.)
#[test]
fn a_struct_the_mod_says_is_send_and_sync_is_kept_or_refused_for_sharing() {
    let mut app = pressing_game(None::<fn(On<Pressed>)>);
    app.insert_resource(ModFailurePolicy::Always(FailureAction::DisableSystem));
    let mut seen = load(
        &mut app,
        r#"
use std::cell::Cell;
use std::rc::Rc;

struct Hits { n: Cell<u32> }
unsafe impl Send for Hits {}
unsafe impl Sync for Hits {}

impl Hits {
    fn bump(&self) -> u32 {
        self.n.set(self.n.get() + 1);
        self.n.get()
    }
}

struct Only<T> { v: T }
unsafe impl Send for Only<i32> {}
unsafe impl Sync for Only<i32> {}

impl<T> Only<T> {
    fn get(&self) -> &T {
        &self.v
    }
}

struct Shared { rc: Rc<u32> }
unsafe impl Send for Shared {}
unsafe impl Sync for Shared {}

impl Shared {
    fn get(&self) -> u32 {
        *self.rc
    }
}

fn setup(mut commands: Commands) {
    let hits = Hits { n: Cell::new(0) };
    commands.spawn(Health { hp: 1.0, hits: 0 }).observe(move |_p: On<Pressed>| {
        info!("hits {}", hits.bump());
    });
}

fn share(mut commands: Commands) {
    let shared = Shared { rc: Rc::new(2) };
    commands.spawn(Health { hp: 2.0, hits: 0 }).observe(move |_p: On<Pressed>| {
        info!("{}", shared.get());
    });
}

fn other(mut commands: Commands) {
    let only = Only { v: Cell::new(3u32) };
    commands.spawn(Health { hp: 3.0, hits: 0 }).observe(move |_p: On<Pressed>| {
        info!("{}", only.get().get());
    });
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, (setup, share, other));
}
"#,
    );
    let notes: Vec<&String> = seen
        .iter()
        .flat_map(|r| match r {
            ModReport::Loaded { notes, .. } => notes.iter().collect(),
            _ => Vec::new(),
        })
        .collect();
    // Vouched for `Only<i32>` only: `Only<Cell<u32>>` is refused, as rustc
    // refuses it.
    assert_eq!(notes.len(), 2, "{seen:?}");
    assert!(
        notes.iter().any(|n| n.contains("captures `only`, a `Only<Cell<u32>>`: `Cell<u32>` cannot be shared between threads safely (error[E0277] in rustc")),
        "{seen:?}"
    );
    let notes: Vec<&&String> = notes.iter().filter(|n| n.contains("`shared`")).collect();
    assert_eq!(notes.len(), 1, "{seen:?}");
    assert!(
        notes[0].contains("captures `shared`, a `Shared`")
            && notes[0].contains("(an `Rc` shares its value with its clones")
            && !notes[0].contains("E0277"),
        "{seen:?}"
    );
    seen.extend(reports(&mut app));
    assert!(!failed(seen.clone()).is_empty(), "{seen:?}");
    app.update();
    assert_eq!(press_all(&mut app), ["hits 1"], "{seen:?}");
    assert_eq!(press_all(&mut app), ["hits 2"]);
}

/// Observes a new entity for each `Tally` asked for, with a closure
/// owning a 4 KiB `Vec` and a `String` it says when dropped (`fill` up
/// to 1000, `more` past it, 1000 less).
const OWNED_CAPTURES: &str = r#"
struct Loud { name: String, big: Vec<u32> }

impl Drop for Loud {
    fn drop(&mut self) {
        info!("drop {} {}", self.name, self.big.len());
    }
}

fn fill(mut commands: Commands, mut tally: ResMut<Tally>) {
    if tally.n < 1000 {
        observe(&mut commands, tally.n);
        tally.n = 0;
    }
}

fn more(mut commands: Commands, mut tally: ResMut<Tally>) {
    if tally.n >= 1000 {
        observe(&mut commands, tally.n - 1000);
        tally.n = 0;
    }
}

fn observe(commands: &mut Commands, n: u32) {
    for i in 0..n {
        let loud = Loud { name: format!("n{i}"), big: vec![7; 1024] };
        commands.spawn(Health { hp: 1.0, hits: 0 }).observe(
            move |p: On<Pressed>, mut q: Query<&mut Health>| {
                let n = loud.big.len() as u32;
                if let Ok(mut h) = q.get_mut(p.entity) {
                    h.hits = n + loud.big[0];
                }
            },
        );
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Update, (fill, more));
}
"#;

/// Many closure observers owning memory: each one's captures are
/// dropped exactly once, when its entity is despawned (by the game) or
/// the mod reloads, and their room (`MAX_CAPTURE_BYTES`, 1 MiB, counting
/// what the `Vec`s and `String`s hold) is free again after.
#[test]
fn many_closure_observers_drop_their_owned_captures_once() {
    let mut app = pressing_game(None::<fn(On<Pressed>)>);
    let base = observers(&mut app);
    let failed = load_failing(&mut app, OWNED_CAPTURES);
    assert!(failed.is_empty(), "{failed:?}");
    let fill = |app: &mut App, n: u32| {
        app.world_mut().resource_mut::<Tally>().n = n;
        app.update();
        (observers(app), failures(app))
    };
    let (observing, failed) = fill(&mut app, 200);
    assert!(failed.is_empty(), "{failed:?}");
    assert_eq!(observing, base + 200);
    assert!(logs(&mut app).is_empty());
    // Past the room: each holds over 4 KiB.
    let (observing, failed) = fill(&mut app, 1100);
    assert_eq!(failed.len(), 1, "{failed:?}");
    assert!(
        failed[0]
            .error
            .contains("more than 1048576 bytes of what closures observing entities capture"),
        "{failed:?}"
    );
    assert_eq!(observing, base + 200, "nothing applied");
    app.update();
    // Pressed: the `Vec` is there, in the mod's memory, each time.
    let mut q = app.world_mut().query::<(Entity, &Health)>();
    let es: Vec<Entity> = q.iter(app.world()).map(|(e, _)| e).collect();
    for _ in 0..2 {
        app.world_mut().commands().trigger(Pressed {
            entity: es[0],
            by: es[0],
            times: 1,
        });
        app.update();
    }
    assert_eq!(app.world().get::<Health>(es[0]).unwrap().hits, 1031);
    assert!(failures(&mut app).is_empty());
    // The game despawns 150 of them: dropped once each, as they go.
    for e in &es[..150] {
        app.world_mut().despawn(*e);
    }
    app.update();
    let mut dropped = logs(&mut app);
    dropped.sort();
    let mut expected: Vec<String> = (0..150).map(|i| format!("drop n{i} 1024")).collect();
    expected.sort();
    assert_eq!(dropped, expected);
    assert_eq!(observers(&mut app), base + 50);
    // Their room is free: 150 more fit.
    let (observing, failed) = fill(&mut app, 150);
    assert!(failed.is_empty(), "{failed:?}");
    assert_eq!(observing, base + 200);
    app.update();
    assert!(logs(&mut app).is_empty(), "none dropped twice");
    // Reloaded: the other 200 are dropped, once.
    let failed = load_failing(&mut app, &OWNED_CAPTURES.replace("vec![7;", "vec![8;"));
    assert!(failed.is_empty(), "{failed:?}");
    assert_eq!(observers(&mut app), base);
    let dropped = logs(&mut app);
    assert_eq!(dropped.len(), 200, "{dropped:?}");
    app.update();
    app.update();
    assert!(logs(&mut app).is_empty(), "none dropped twice");
}

/// A captured `Vec` that grows on each event counts against the room
/// for captures as it grows: the event that takes it past 1 MiB fails,
/// changing nothing, and the observer keeps the captures from before.
#[test]
fn growing_owned_captures_stay_within_the_limit() {
    let mut app = pressing_game(None::<fn(On<Pressed>)>);
    let failed = load_failing(
        &mut app,
        r#"
struct Loud(Vec<u32>);

impl Drop for Loud {
    fn drop(&mut self) {
        info!("drop {}", self.0.len());
    }
}

fn setup(mut commands: Commands) {
    let mut loud = Loud(Vec::new());
    commands.spawn(Health { hp: 1.0, hits: 0 }).observe(move |_p: On<Pressed>| {
        for i in 0..100000u32 {
            loud.0.push(i);
        }
        info!("holds {}", loud.0.len());
    });
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, setup);
}
"#,
    );
    assert!(failed.is_empty(), "{failed:?}");
    app.update();
    let mut q = app.world_mut().query::<(Entity, &Health)>();
    let e = q.iter(app.world()).next().unwrap().0;
    let (mut failed, mut said) = (Vec::new(), Vec::new());
    for _ in 0..3 {
        app.world_mut().commands().trigger(Pressed {
            entity: e,
            by: e,
            times: 1,
        });
        app.update();
        failed.extend(failures(&mut app));
        said.extend(logs(&mut app));
    }
    assert_eq!(failed.len(), 1, "{failed:?}");
    assert!(
        failed[0]
            .error
            .contains("more than 1048576 bytes of what closures observing entities capture"),
        "{failed:?}"
    );
    assert_eq!(said, ["holds 100000", "holds 200000", "holds 300000"]);
    app.world_mut().despawn(e);
    app.update();
    assert_eq!(logs(&mut app), ["drop 200000"], "the captures from before");
}

/// Pressed on every entity with a `Health`, then a frame: what the mod
/// said.
fn press_all(app: &mut App) -> Vec<String> {
    let mut q = app.world_mut().query::<(Entity, &Health)>();
    let es: Vec<Entity> = q.iter(app.world()).map(|(e, _)| e).collect();
    for e in es {
        app.world_mut().commands().trigger(Pressed {
            entity: e,
            by: e,
            times: 1,
        });
    }
    app.update();
    logs(app)
}

/// A captured `HashMap` (and a `VecDeque`) that grows on each event
/// counts against the room for captures, its slots and what its keys and
/// values own: the event that takes it past 1 MiB fails, changing
/// nothing, and the captures from before are the ones dropped, once.
#[test]
fn growing_map_captures_stay_within_the_limit() {
    let mut app = pressing_game(None::<fn(On<Pressed>)>);
    let failed = load_failing(
        &mut app,
        r#"
use std::collections::{HashMap, VecDeque};

struct Loud { names: HashMap<u32, String>, queue: VecDeque<u32> }

impl Drop for Loud {
    fn drop(&mut self) {
        info!("drop {} {}", self.names.len(), self.queue.len());
    }
}

fn setup(mut commands: Commands) {
    let mut loud = Loud { names: HashMap::new(), queue: VecDeque::new() };
    commands.spawn(Health { hp: 1.0, hits: 0 }).observe(move |_p: On<Pressed>| {
        let start = loud.names.len() as u32;
        for i in start..start + 200 {
            loud.names.insert(i, "n".repeat(1000));
        }
        loud.queue.push_back(start);
        info!("holds {} {}", loud.names.len(), loud.names[&start].len());
    });
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, setup);
}
"#,
    );
    assert!(failed.is_empty(), "{failed:?}");
    app.update();
    // Some events fit, then one fails (and the policy disables the
    // observer).
    let (mut failed, mut said, mut kept) = (Vec::new(), Vec::new(), 0);
    while failed.is_empty() && kept < 10 {
        said.extend(press_all(&mut app));
        failed.extend(failures(&mut app));
        kept += 1;
    }
    kept -= 1;
    assert!((1..9).contains(&kept), "{failed:?} {said:?}");
    assert_eq!(failed.len(), 1, "{failed:?}");
    assert!(
        failed[0]
            .error
            .contains("more than 1048576 bytes of what closures observing entities capture"),
        "{failed:?}"
    );
    let expected: Vec<String> = (1..=kept + 1)
        .map(|n| format!("holds {} 1000", n * 200))
        .collect();
    assert_eq!(said, expected);
    let mut q = app.world_mut().query::<(Entity, &Health)>();
    let e = q.iter(app.world()).next().unwrap().0;
    app.world_mut().despawn(e);
    app.update();
    assert_eq!(logs(&mut app), [format!("drop {} {kept}", kept * 200)]);
    app.update();
    assert!(logs(&mut app).is_empty(), "dropped once");
}

/// A closure observer's collections start again on reload (Bevy builds
/// the observer again), the old ones dropped once in the old version, and
/// once more at unload.
#[test]
fn a_reload_starts_captured_collections_again_and_drops_the_old() {
    let mut app = pressing_game(None::<fn(On<Pressed>)>);
    let source = r#"
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

struct Loud { counts: HashMap<String, u32>, order: VecDeque<String>, sorted: BTreeMap<u32, u32>, set: HashSet<u32> }

impl Drop for Loud {
    fn drop(&mut self) {
        info!("VERSION drop {} {} {} {}", self.counts["a"], self.order.len(), self.sorted.len(), self.set.len());
    }
}

fn setup(mut commands: Commands, mut done: Local<bool>) {
    if *done {
        return;
    }
    *done = true;
    let mut loud = Loud { counts: HashMap::new(), order: VecDeque::new(), sorted: BTreeMap::new(), set: HashSet::new() };
    loud.counts.insert("a".to_string(), 0);
    commands.spawn(Health { hp: 1.0, hits: 0 }).observe(move |_p: On<Pressed>| {
        *loud.counts.get_mut("a").unwrap() += 1;
        let n = loud.counts["a"];
        loud.order.push_front(format!("{n}"));
        loud.sorted.insert(n, n * 2);
        loud.set.insert(n % 2);
        info!("VERSION count {} {:?} {:?}", n, loud.order.front(), loud.sorted.get(&n));
    });
}

pub fn plugin(app: &mut App) {
    app.add_systems(Update, setup);
}
"#;
    let failed = load_failing(&mut app, &source.replace("VERSION", "v1"));
    assert!(failed.is_empty(), "{failed:?}");
    app.update();
    let mut said = press_all(&mut app);
    said.extend(press_all(&mut app));
    assert_eq!(
        said,
        [
            "v1 count 1 Some(\"1\") Some(2)",
            "v1 count 2 Some(\"2\") Some(4)"
        ]
    );
    let failed = load_failing(&mut app, &source.replace("VERSION", "v2"));
    assert!(failed.is_empty(), "{failed:?}");
    assert_eq!(logs(&mut app), ["v1 drop 2 2 2 2"]);
    app.update();
    // Each `Health` pressed: only the new observer is there.
    assert_eq!(press_all(&mut app), ["v2 count 1 Some(\"1\") Some(2)"]);
    assert!(failures(&mut app).is_empty());
    unload(&mut app, "events.ox");
    assert_eq!(logs(&mut app), ["v2 drop 1 1 1 1"]);
    app.update();
    assert!(logs(&mut app).is_empty(), "dropped once");
}

/// Dropping captures runs the mod's code under its limits: a `Drop`
/// that never ends runs out of fuel and is reported, and the game runs
/// on.
#[test]
fn a_captures_drop_runs_out_of_fuel() {
    let mut app = pressing_game(None::<fn(On<Pressed>)>);
    let failed = load_failing(
        &mut app,
        r#"
struct Spin(String);

impl Drop for Spin {
    fn drop(&mut self) {
        let mut n = 0u64;
        while self.0.len() > 0 {
            n += 1;
        }
        info!("{n}");
    }
}

fn setup(mut commands: Commands) {
    let spin = Spin(String::from("x"));
    commands.spawn(Health { hp: 1.0, hits: 0 }).observe(move |_p: On<Pressed>| {
        info!("{}", spin.0);
    });
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, setup);
}
"#,
    );
    assert!(failed.is_empty(), "{failed:?}");
    app.update();
    let mut q = app.world_mut().query::<(Entity, &Health)>();
    let e = q.iter(app.world()).next().unwrap().0;
    app.world_mut().despawn(e);
    app.update();
    let failed = failures(&mut app);
    assert_eq!(failed.len(), 1, "{failed:?}");
    assert!(failed[0].error.contains("fuel"), "{failed:?}");
    app.update();
}

/// What a closure observer's captures own (`HeapShape`) and what drops
/// them cross in a module compiled ahead of time: its metadata says so.
#[test]
fn owned_captures_cross_in_a_modules_metadata() {
    let app = pressing_game(None::<fn(On<Pressed>)>);
    let prelude = app
        .world()
        .resource::<oxeon::OxeonBindings>()
        .prelude
        .clone();
    let source = r#"
struct Loud(String);
impl Drop for Loud {
    fn drop(&mut self) { info!("{}", self.0); }
}
enum Held { None, Some(Box<Loud>) }

fn setup(mut commands: Commands) {
    let names = vec![String::from("a")];
    let held = Held::Some(Box::new(Loud(String::from("b"))));
    commands.spawn(Health { hp: 1.0, hits: 0 }).observe(move |_p: On<Pressed>| {
        if let Held::Some(l) = &held {
            info!("{} {}", names.len(), l.0);
        }
    });
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, setup);
}
"#;
    let compiled = oxeon_compiler::compile_with_prelude(source, &prelude).unwrap();
    let module = oxeon_compiler::metadata::embed(&compiled, &prelude);
    let loaded = oxeon_compiler::metadata::load(&module, &prelude).unwrap();
    assert_eq!(loaded.systems, compiled.systems);
    let captures = loaded
        .systems
        .iter()
        .find_map(|s| match s.params.first() {
            Some(oxeon_compiler::SystemParam::Captures { heap, drop, .. }) => Some((heap, drop)),
            _ => None,
        })
        .expect("a closure observer");
    assert!(!captures.0.is_plain(), "{captures:?}");
    assert!(
        captures.1.as_deref().is_some_and(|d| d.ends_with(" drop")),
        "{captures:?}"
    );
}

/// An observer runs more than once: a closure that moves out of what it
/// captures (Rust's `FnOnce`) is refused, as rustc refuses it (E0525).
#[test]
fn a_closure_observer_moving_out_of_its_captures_is_refused_as_in_rust() {
    let mut app = pressing_game(None::<fn(On<Pressed>)>);
    let seen = load(
        &mut app,
        r#"
fn setup(mut commands: Commands) {
    let name = String::from("x");
    commands.spawn(Health { hp: 1.0, hits: 0 }).observe(move |_p: On<Pressed>| {
        drop(name);
    });
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, setup);
}
"#,
    );
    let errors: Vec<&String> = seen
        .iter()
        .flat_map(|r| match r {
            ModReport::CompileFailed { errors, .. } => errors.iter().collect(),
            _ => Vec::new(),
        })
        .collect();
    assert!(
        errors.iter().any(|e| e.contains("error[E0525]: expected a closure that implements the `FnMut` trait, but this closure only implements `FnOnce`")),
        "{seen:?}"
    );
}

/// Bevy's own entities are out of a mod's reach, even named by their
/// bits (`Entity::from_bits`): a resource's (Bevy keeps resources on
/// entities), an observer's (the game's, or another mod's), a window's.
/// A command on one does nothing, as on a despawned entity, and a mod's
/// queries don't list them; the game's own entities stay the mod's to
/// change and despawn.
#[test]
fn bevys_own_entities_are_out_of_a_mods_reach() {
    let mut app = game_with(|app| {
        app.register_type::<bevy_window::Window>()
            .expose_bevy_to_mods()
            .add_observer(|_: On<Damage>, mut tally: ResMut<Tally>| tally.n += 1);
    });
    let world = app.world_mut();
    let resource = world.resource_entity::<Tally>().expect("a resource entity");
    let observer = world
        .query_filtered::<Entity, With<bevy_ecs::observer::Observer>>()
        .iter(world)
        .next()
        .expect("the game's observer");
    let window = world.spawn(bevy_window::Window::default()).id();
    let gone = world.spawn(Health::default()).id();
    let kept = world.spawn(Health::default()).id();
    let (r, o, w, g) = (
        resource.to_bits(),
        observer.to_bits(),
        window.to_bits(),
        gone.to_bits(),
    );
    let loaded = load(
        &mut app,
        &format!(
            "fn poke(mut commands: Commands, q: Query<Entity>) {{\n\
                 let mut n = 0;\n\
                 for _ in &q {{ n += 1; }}\n\
                 info!(\"{{n}}\");\n\
                 commands.entity(Entity::from_bits({r})).insert(Health {{ hp: 1.0, hits: 0 }});\n\
                 commands.entity(Entity::from_bits({r})).despawn();\n\
                 commands.entity(Entity::from_bits({o})).despawn();\n\
                 commands.entity(Entity::from_bits({w})).despawn();\n\
                 commands.entity(Entity::from_bits({g})).despawn();\n\
             }}\n\
             pub fn plugin(app: &mut App) {{ app.add_systems(Update, poke); }}"
        ),
    );
    assert!(
        matches!(loaded.last(), Some(ModReport::Loaded { .. })),
        "{loaded:?}"
    );
    frame(&mut app, &[1.0]);
    frame(&mut app, &[1.0]);
    assert!(failures(&mut app).is_empty());
    let world = app.world_mut();
    assert_eq!(world.resource::<Tally>().n, 2, "the game's observer runs");
    assert!(world.get::<Health>(resource).is_none());
    assert!(world.get_entity(window).is_ok());
    assert!(
        world.get_entity(gone).is_err(),
        "the game's entity is the mod's"
    );
    assert!(world.get_entity(kept).is_ok());
    // The mod's query lists the game's entities only.
    let games = world
        .query_filtered::<Entity, (
            Without<bevy_ecs::resource::IsResource>,
            Without<bevy_ecs::observer::Observer>,
            Without<bevy_window::Window>,
        )>()
        .iter(world)
        .count();
    let all = world.query::<Entity>().iter(world).count();
    assert!(games < all);
    let lines = logs(&mut app);
    assert_eq!(lines.last(), Some(&games.to_string()), "{lines:?}");
    // Putting an entity under one of Bevy's is refused: the call fails.
    let loaded = load_as(
        &mut app,
        "adopt.ox",
        &format!(
            "fn adopt(mut commands: Commands) {{ commands.spawn((Health {{ hp: 1.0, hits: 0 }}, ChildOf(Entity::from_bits({w})))); }}\n\
             pub fn plugin(app: &mut App) {{ app.add_systems(Update, adopt); }}"
        ),
    );
    frame(&mut app, &[]);
    let failed: Vec<_> = loaded
        .into_iter()
        .chain(reports(&mut app))
        .filter_map(|r| match r {
            ModReport::Failed(f) => Some(f.error),
            _ => None,
        })
        .collect();
    assert!(
        failed.iter().any(|e| e.contains("it's Bevy's own")),
        "{failed:?}"
    );
    assert!(
        app.world()
            .get::<bevy_ecs::hierarchy::Children>(window)
            .is_none()
    );
}

/// A mod's lifecycle observer whose commands set off what it observes
/// (`On<Add<Health>>` spawning a `Health`) nests as deep as a trigger
/// loop, then fails, reported, instead of overflowing the stack.
#[test]
fn a_lifecycle_observer_that_sets_itself_off_is_stopped() {
    let mut app = game();
    app.insert_resource(ModFailurePolicy::Always(FailureAction::DisableSystem));
    let loaded = load(
        &mut app,
        r#"
fn on_add(_add: On<Add<Health>>, mut commands: Commands) {
    commands.spawn(Health { hp: 1.0, hits: 0 });
}

fn start(mut commands: Commands) {
    commands.spawn(Health { hp: 1.0, hits: 0 });
}

pub fn plugin(app: &mut App) {
    app.add_observer(on_add);
    app.add_systems(Startup, start);
}
"#,
    );
    let mut failed: Vec<_> = loaded
        .into_iter()
        .filter_map(|r| match r {
            ModReport::Failed(f) => Some(f),
            _ => None,
        })
        .collect();
    app.update();
    failed.extend(failures(&mut app));
    assert_eq!(failed.len(), 1, "{failed:?}");
    assert!(failed[0].error.contains("nested 64 deep"), "{failed:?}");
    // `start`'s, and those of the observers nested 1 to 63 deep.
    let world = app.world_mut();
    assert_eq!(world.query::<&Health>().iter(world).count(), 64);
}

/// The members of a squad, despawned with it (Bevy's `linked_spawn`).
#[derive(Component, Reflect)]
#[relationship(relationship_target = Squad)]
struct MemberOf(Entity);

#[derive(Component, Reflect, Default)]
#[reflect(Component)]
#[relationship_target(relationship = MemberOf, linked_spawn)]
struct Squad(Vec<Entity>);

#[derive(Component, Reflect)]
#[reflect(Component)]
struct Aim {
    at: Entity,
    next: Option<Entity>,
}

/// Entities in a `Vec` and an `Option` are checked as single fields are:
/// a relationship target naming a resource's entity (Bevy despawns its
/// members with it) fails the call, one naming the game's entities
/// doesn't; and `observe` on Bevy's own entity does nothing.
#[test]
fn entities_in_vecs_and_options_are_out_of_reach_too() {
    let mut app = game_with(|app| {
        app.register_type::<MemberOf>()
            .expose_to_mods::<Squad>()
            .expose_to_mods::<Aim>();
    });
    let world = app.world_mut();
    let resource = world.resource_entity::<Tally>().expect("a resource entity");
    let member = world.spawn(Health::default()).id();
    let (r, g) = (resource.to_bits(), member.to_bits());
    let observers = |app: &mut App| {
        let world = app.world_mut();
        world
            .query_filtered::<Entity, With<bevy_ecs::observer::Observer>>()
            .iter(world)
            .count()
    };
    let base = observers(&mut app);
    let run = |app: &mut App, name: &str, body: String| -> Vec<String> {
        let loaded = load_as(
            app,
            name,
            &format!(
                "fn on_gone(_gone: On<Remove<Health>>) {{}}\n\
                 fn go(mut commands: Commands) {{ {body} }}\n\
                 pub fn plugin(app: &mut App) {{ app.add_systems(Update, go); }}"
            ),
        );
        app.update();
        loaded
            .into_iter()
            .chain(reports(app))
            .filter_map(|r| match r {
                ModReport::Failed(f) => Some(f.error),
                ModReport::CompileFailed { .. } => Some(format!("{r:?}")),
                _ => None,
            })
            .collect()
    };
    for (name, body) in [
        (
            "vec.ox",
            format!("commands.spawn(Squad(vec![Entity::from_bits({r})]));"),
        ),
        (
            "option.ox",
            format!(
                "commands.spawn(Aim {{ at: Entity::PLACEHOLDER, next: Some(Entity::from_bits({r})) }});"
            ),
        ),
        (
            "field.ox",
            format!("commands.spawn(Aim {{ at: Entity::from_bits({r}), next: None }});"),
        ),
    ] {
        let failed = run(&mut app, name, body);
        assert!(
            !failed.is_empty() && failed.iter().all(|e| e.contains("it's Bevy's own")),
            "{name}: {failed:?}"
        );
    }
    // Observing Bevy's own entity does nothing, as observing a gone one.
    let failed = run(
        &mut app,
        "observe.ox",
        format!("commands.entity(Entity::from_bits({r})).observe(on_gone);"),
    );
    assert!(failed.is_empty(), "{failed:?}");
    assert_eq!(observers(&mut app), base);
    // The game's entities stay the mod's: a squad of them goes with it.
    let failed = run(
        &mut app,
        "squad.ox",
        format!(
            "let squad = commands.spawn(Squad(vec![Entity::from_bits({g})])).id();\n\
             commands.entity(squad).despawn();"
        ),
    );
    assert!(failed.is_empty(), "{failed:?}");
    let world = app.world_mut();
    assert!(
        world.get_entity(member).is_err(),
        "despawned with its squad"
    );
    assert!(world.get_entity(resource).is_ok());
    assert!(world.get::<Squad>(resource).is_none());
}

/// A module whose metadata gives a closure observer's captures a shape
/// the host can't follow to an end (tampered with, or built by
/// something else) doesn't load: a node holding itself but through a
/// `Vec` or `Box` (directly, or through an enum or an array), or arrays
/// of arrays unfolding past `HeapShape::MAX_UNFOLDED`. A type holding
/// itself through a `Box` (a list) loads.
#[test]
fn tampered_capture_shapes_are_refused_when_a_module_loads() {
    use oxeon_compiler::{HeapNode, HeapShape, SystemParam};
    let app = pressing_game(None::<fn(On<Pressed>)>);
    let prelude = app
        .world()
        .resource::<oxeon::OxeonBindings>()
        .prelude
        .clone();
    let source = r#"
enum List { Nil, Cons(String, Box<List>) }

fn setup(mut commands: Commands) {
    let list = List::Cons(String::from("a"), Box::new(List::Cons(String::from("b"), Box::new(List::Nil))));
    commands.spawn(Health { hp: 1.0, hits: 0 }).observe(move |_p: On<Pressed>| {
        if let List::Cons(s, _) = &list {
            info!("{s}");
        }
    });
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, setup);
}
"#;
    let mut compiled = oxeon_compiler::compile_with_prelude(source, &prelude).unwrap();
    // The compiler's own (the list holds itself through its `Box`).
    let own = compiled
        .systems
        .iter()
        .find_map(|s| match s.params.first() {
            Some(SystemParam::Captures { heap, .. }) => Some(heap.clone()),
            _ => None,
        })
        .unwrap();
    assert!(own.check().is_ok(), "{own:?}");
    let mut with = |nodes: Vec<HeapNode>| {
        for s in &mut compiled.systems {
            if let Some(SystemParam::Captures { heap, .. }) = s.params.first_mut() {
                heap.nodes = nodes.clone();
            }
        }
        let module = oxeon_compiler::metadata::embed(&compiled, &prelude);
        oxeon_compiler::metadata::load(&module, &prelude).map(|_| ())
    };

    assert!(with(own.nodes.clone()).is_ok());
    let vec_of = |elem| HeapNode::Vec {
        size: 4,
        align: 4,
        elem: Some(elem),
    };
    let bad = [
        vec![HeapNode::Fields(vec![(0, 0)])],
        vec![
            HeapNode::Fields(vec![(0, 1)]),
            HeapNode::Enum(vec![vec![], vec![(4, 0)]]),
        ],
        vec![HeapNode::Array {
            stride: 4,
            len: 2,
            elem: 0,
        }],
        vec![
            HeapNode::Array {
                stride: 1,
                len: 1 << 20,
                elem: 1,
            },
            HeapNode::Array {
                stride: 1,
                len: 1 << 20,
                elem: 2,
            },
            vec_of(2),
        ],
        vec![
            HeapNode::Array {
                stride: 0,
                len: 4,
                elem: 1,
            },
            vec_of(1),
        ],
        vec![HeapNode::Box {
            size: 4,
            align: 3,
            inner: None,
        }],
        vec![HeapNode::Table {
            key: table_slots(None),
            value: oxeon_compiler::Slots {
                size: 4,
                align: 16,
                elem: None,
            },
        }],
        vec![HeapNode::Table {
            key: table_slots(Some(1)),
            value: table_slots(None),
        }],
    ];
    for nodes in bad {
        let shape = HeapShape {
            nodes: nodes.clone(),
        };
        assert!(shape.check().is_err(), "{nodes:?}");
        assert!(with(nodes.clone()).is_err(), "{nodes:?}");
    }
    // Holding itself through a `Vec` takes memory each time round: fine.
    assert!(with(vec![HeapNode::Fields(vec![(0, 1)]), vec_of(0)]).is_ok());
    // A map's keys and values (a `HashMap<String, Vec<..>>`) cross too,
    // holding the map again through their memory.
    let map = vec![
        HeapNode::Fields(vec![(0, 1)]),
        HeapNode::Table {
            key: table_slots(Some(2)),
            value: table_slots(Some(0)),
        },
        vec_of(0),
    ];
    assert!(with(map.clone()).is_ok());
    let module = {
        for s in &mut compiled.systems {
            if let Some(SystemParam::Captures { heap, .. }) = s.params.first_mut() {
                heap.nodes = map.clone();
            }
        }
        oxeon_compiler::metadata::embed(&compiled, &prelude)
    };
    let loaded = oxeon_compiler::metadata::load(&module, &prelude).unwrap();
    assert!(loaded.systems.iter().any(|s| matches!(
        s.params.first(),
        Some(SystemParam::Captures { heap, .. }) if heap.nodes == map
    )));
}

/// A [`HeapNode::Table`]'s keys or values, 12 bytes each.
fn table_slots(elem: Option<u32>) -> oxeon_compiler::Slots {
    oxeon_compiler::Slots {
        size: 12,
        align: 4,
        elem,
    }
}

/// The closure of an `observe` that doesn't apply is dropped, as Bevy
/// drops a command's: its entity gone by then, or the call failing a
/// check after it returned (here: 65 observers on one entity, past the
/// limit of 64), each once.
#[test]
fn closures_of_observes_that_dont_apply_are_dropped() {
    let mut app = pressing_game(None::<fn(On<Pressed>)>);
    let failed = load_failing(
        &mut app,
        r#"
struct Loud(String);

impl Drop for Loud {
    fn drop(&mut self) {
        info!("drop {}", self.0);
    }
}

fn gone(mut commands: Commands) {
    let e = commands.spawn(Health { hp: 1.0, hits: 0 }).id();
    commands.entity(e).despawn();
    let loud = Loud(String::from("gone"));
    commands.entity(e).observe(move |_p: On<Pressed>| {
        info!("{}", loud.0);
    });
}

fn many(mut commands: Commands, mut tally: ResMut<Tally>) {
    if tally.n == 0 {
        return;
    }
    tally.n = 0;
    let e = commands.spawn(Health { hp: 1.0, hits: 0 }).id();
    for i in 0..65 {
        let loud = Loud(format!("n{i}"));
        commands.entity(e).observe(move |_p: On<Pressed>| {
            info!("{}", loud.0);
        });
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, gone);
    app.add_systems(Update, many);
}
"#,
    );
    assert!(failed.is_empty(), "{failed:?}");
    let base = observers(&mut app);
    app.update();
    assert_eq!(logs(&mut app), ["drop gone"]);
    app.world_mut().resource_mut::<Tally>().n = 1;
    app.update();
    let failed = failures(&mut app);
    assert_eq!(failed.len(), 1, "{failed:?}");
    assert!(
        failed[0]
            .error
            .contains("more than 64 observers on one entity"),
        "{failed:?}"
    );
    app.update();
    let mut dropped = logs(&mut app);
    dropped.sort();
    let mut expected: Vec<String> = (0..65).map(|i| format!("drop n{i}")).collect();
    expected.sort();
    assert_eq!(dropped, expected);
    assert_eq!(observers(&mut app), base);
    app.update();
    assert!(logs(&mut app).is_empty(), "none dropped twice");
}

/// Captured enums are followed by the variant their tag names, as
/// Oxeon lays them out (the tag is the variant's index, at offset 0,
/// whatever discriminants the enum gives: `A = 5`), and `Option`s of a
/// `Box` or `String` (which Rust lays out with a niche, Oxeon with a
/// tag) the same: each keeps what it holds between events, and is
/// dropped once.
#[test]
fn captured_enums_with_discriminants_and_options_keep_what_they_hold() {
    let mut app = pressing_game(None::<fn(On<Pressed>)>);
    let failed = load_failing(
        &mut app,
        r#"
struct Loud(String);

impl Drop for Loud {
    fn drop(&mut self) {
        info!("drop {}", self.0);
    }
}

#[repr(u32)]
enum Held {
    Empty = 5,
    Name(String) = 9,
    Both(String, Box<Loud>) = 2,
}

fn setup(mut commands: Commands) {
    let mut held = Held::Name(String::from("x"));
    let mut boxed: Option<Box<Loud>> = Some(Box::new(Loud(String::from("boxed"))));
    let mut name: Option<String> = None;
    commands.spawn(Health { hp: 1.0, hits: 0 }).observe(move |_p: On<Pressed>| {
        match &held {
            Held::Empty => info!("empty"),
            Held::Name(s) => info!("name {s}"),
            Held::Both(s, l) => info!("both {s} {}", l.0),
        }
        info!("{:?} {}", name, boxed.as_ref().map_or("none", |b| b.0.as_str()));
        held = match &held {
            Held::Name(s) => Held::Both(format!("{s}y"), Box::new(Loud(String::from("both")))),
            Held::Both(..) => Held::Empty,
            Held::Empty => Held::Both(String::from("z"), Box::new(Loud(String::from("again")))),
        };
        name = Some(String::from("named"));
        if boxed.is_none() {
            boxed = Some(Box::new(Loud(String::from("never"))));
        }
    });
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, setup);
}
"#,
    );
    assert!(failed.is_empty(), "{failed:?}");
    app.update();
    let mut q = app.world_mut().query::<(Entity, &Health)>();
    let e = q.iter(app.world()).next().unwrap().0;
    let mut said = Vec::new();
    for _ in 0..3 {
        app.world_mut().commands().trigger(Pressed {
            entity: e,
            by: e,
            times: 1,
        });
        app.update();
        said.extend(logs(&mut app));
    }
    assert!(failures(&mut app).is_empty());
    assert_eq!(
        said,
        [
            "name x",
            "None boxed",
            "both xy both",
            "Some(\"named\") boxed",
            "drop both",
            "empty",
            "Some(\"named\") boxed",
        ]
    );
    app.world_mut().despawn(e);
    app.update();
    let mut dropped = logs(&mut app);
    dropped.sort();
    assert_eq!(dropped, ["drop again", "drop boxed"]);
}
