//! A mod's own types are its own by their full path: a struct it declares
//! with the name of one of the game's (`mine::Health` beside the game's
//! `Health`) is another type, as in Rust. Its events, components and
//! resources never reach the game's, and the game's still work by their
//! own names.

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

#[derive(Event, Reflect, Clone)]
struct Damage {
    amount: f32,
}

#[derive(Message, Reflect, Clone)]
struct Hit {
    amount: f32,
}

#[derive(Resource, Reflect, Default)]
#[reflect(Resource, Component)]
struct Tally {
    n: u32,
}

/// How often the game's own observer of `Damage` ran.
#[derive(Resource, Default)]
struct GameHeard(u32);

/// The damage the game deals this frame, if any.
#[derive(Resource, Default)]
struct Deal(Vec<f32>);

fn deal(mut commands: Commands, mut deal: ResMut<Deal>) {
    for amount in deal.0.drain(..) {
        commands.trigger(Damage { amount });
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
    .init_resource::<Deal>()
    .init_resource::<Tally>()
    .init_resource::<GameHeard>()
    .expose_to_mods::<Health>()
    .expose_to_mods::<Tally>()
    .expose_event_to_mods::<Damage>()
    .add_message::<Hit>()
    .expose_message_to_mods::<Hit>()
    .add_observer(|_: On<Damage>, mut heard: ResMut<GameHeard>| heard.0 += 1)
    .add_systems(Update, deal)
    .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(
        100,
    )));
    app.world_mut().spawn(Health { hp: 10.0, hits: 0 });
    app.finish();
    app.cleanup();
    app
}

/// Loads `source` as the mod `name`; panics unless it loads.
fn load_as(app: &mut App, name: &str, source: &str) {
    app.world_mut().write_message(LoadModSource {
        name: name.to_owned(),
        source: source.to_owned(),
    });
    let mut seen = Vec::new();
    for _ in 0..5 {
        app.update();
        seen.extend(
            app.world_mut()
                .resource_mut::<bevy_ecs::message::Messages<ModReport>>()
                .drain(),
        );
        if seen.iter().any(|r| matches!(r, ModReport::Loaded { .. })) {
            return;
        }
        if seen
            .iter()
            .any(|r| matches!(r, ModReport::CompileFailed { .. } | ModReport::Failed(_)))
        {
            break;
        }
    }
    panic!("the mod didn't load: {seen:?}");
}

fn logs(app: &mut App) -> Vec<String> {
    app.world_mut()
        .resource_mut::<bevy_ecs::message::Messages<ModLog>>()
        .drain()
        .map(|l| l.text)
        .collect()
}

/// The game's `Health` components.
fn game_healths(app: &mut App) -> Vec<(f32, u32)> {
    let mut q = app.world_mut().query::<&Health>();
    q.iter(app.world()).map(|h| (h.hp, h.hits)).collect()
}

/// A mod's own `mine::Damage` is its event: triggering it runs the mod's
/// observer of `On<mine::Damage>`, not its observer of the game's
/// `Damage` nor the game's; the game's `Damage` runs only those.
#[test]
fn a_mods_own_event_named_like_the_games_is_its_own() {
    let mut app = game();
    load_as(
        &mut app,
        "events.ox",
        r#"
mod mine {
    #[derive(Event)]
    pub struct Damage {
        pub amount: f32,
    }
}

fn fire(mut commands: Commands) {
    commands.trigger(mine::Damage { amount: 2.0 });
}

fn on_own(d: On<mine::Damage>) {
    info!("own {}", d.amount);
}

fn on_game(d: On<Damage>) {
    info!("game {}", d.amount);
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, fire);
    app.add_observer(on_own);
    app.add_observer(on_game);
}
"#,
    );
    assert_eq!(logs(&mut app), ["own 2"]);
    assert_eq!(app.world().resource::<GameHeard>().0, 0);

    app.world_mut().resource_mut::<Deal>().0 = vec![3.0];
    app.update();
    assert_eq!(logs(&mut app), ["game 3"]);
    assert_eq!(app.world().resource::<GameHeard>().0, 1);
}

/// A mod's own `mine::Health`, laid out as the game's `Health`, is its
/// component: spawning it adds none of the game's, and its query of it
/// doesn't see the game's, nor its query of the game's its own; a
/// query's filters tell them apart too.
#[test]
fn a_mods_own_component_named_like_the_games_is_its_own() {
    let mut app = game();
    load_as(
        &mut app,
        "components.ox",
        r#"
mod mine {
    #[derive(Component)]
    pub struct Health {
        pub hp: f32,
        pub hits: u32,
    }
}

fn setup(mut commands: Commands) {
    commands.spawn(mine::Health { hp: 7.0, hits: 1 });
}

fn count(own: Query<&mine::Health>, game: Query<&Health>) {
    let (mut n, mut hp) = (0, 0.0);
    for h in &own {
        n += 1;
        hp += h.hp;
    }
    let (mut game_n, mut game_hp) = (0, 0.0);
    for h in &game {
        game_n += 1;
        game_hp += h.hp;
    }
    info!("own {} {} game {} {}", n, hp, game_n, game_hp);
}

fn filtered(with: Query<&Health, With<mine::Health>>, without: Query<&mine::Health, Without<Health>>) {
    let (mut a, mut b) = (0, 0);
    for _ in &with {
        a += 1;
    }
    for _ in &without {
        b += 1;
    }
    info!("with {} without {}", a, b);
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, setup);
    app.add_systems(Update, (count, filtered).chain());
}
"#,
    );
    logs(&mut app);
    app.update();
    assert_eq!(logs(&mut app), ["own 1 7 game 1 10", "with 0 without 1"]);
    assert_eq!(game_healths(&mut app), [(10.0, 0)]);
}

/// At a mod's root, its own `Damage` and `Health` shadow the game's, as a
/// module's items shadow a glob import in Rust: they're the mod's event
/// and component, and `bevy::prelude::Damage`/`Health` still name the
/// game's.
#[test]
fn a_mods_own_root_types_named_like_the_games_are_its_own() {
    let mut app = game();
    load_as(
        &mut app,
        "root.ox",
        r#"
use bevy::prelude::*;

#[derive(Event)]
pub struct Damage {
    pub amount: f32,
}

#[derive(Component)]
pub struct Health {
    pub hp: f32,
    pub hits: u32,
}

fn setup(mut commands: Commands) {
    commands.spawn(Health { hp: 7.0, hits: 1 });
    commands.trigger(Damage { amount: 2.0 });
}

fn on_own(d: On<Damage>) {
    info!("own {}", d.amount);
}

fn on_game(d: On<bevy::prelude::Damage>) {
    info!("game {}", d.amount);
}

fn count(own: Query<&Health>, game: Query<&bevy::prelude::Health>) {
    let (mut n, mut hp) = (0, 0.0);
    for h in &own {
        n += 1;
        hp += h.hp;
    }
    let (mut game_n, mut game_hp) = (0, 0.0);
    for h in &game {
        game_n += 1;
        game_hp += h.hp;
    }
    info!("own {} {} game {} {}", n, hp, game_n, game_hp);
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, setup);
    app.add_systems(Update, count);
    app.add_observer(on_own);
    app.add_observer(on_game);
}
"#,
    );
    let first = logs(&mut app);
    assert!(first.contains(&"own 2".to_owned()), "{first:?}");
    assert!(!first.iter().any(|l| l.starts_with("game")), "{first:?}");
    assert_eq!(app.world().resource::<GameHeard>().0, 0);
    app.world_mut().resource_mut::<Deal>().0 = vec![3.0];
    app.update();
    // The game's `deal` and the mod's `count` run in no set order.
    let mut heard = logs(&mut app);
    heard.sort();
    assert_eq!(heard, ["game 3", "own 1 7 game 1 10"]);
    assert_eq!(app.world().resource::<GameHeard>().0, 1);
    assert_eq!(game_healths(&mut app), [(10.0, 0)]);
}

/// A mod's own `mine::Tally` is its resource: writing it leaves the
/// game's `Tally` as it was, and the game's still reads and writes by
/// its name.
#[test]
fn a_mods_own_resource_named_like_the_games_is_its_own() {
    let mut app = game();
    load_as(
        &mut app,
        "resources.ox",
        r#"
mod mine {
    #[derive(Resource, Default)]
    pub struct Tally {
        pub n: u32,
    }
}

fn bump(mut own: ResMut<mine::Tally>, mut game: ResMut<Tally>) {
    own.n += 1;
    game.n += 10;
    info!("own {} game {}", own.n, game.n);
}

pub fn plugin(app: &mut App) {
    app.init_resource::<mine::Tally>();
    app.add_systems(Update, bump);
}
"#,
    );
    logs(&mut app);
    app.world_mut().resource_mut::<Tally>().n = 0;
    app.update();
    app.update();
    assert_eq!(logs(&mut app), ["own 2 game 10", "own 3 game 20"]);
    assert_eq!(app.world().resource::<Tally>().n, 20);
}

/// Two mods' own types of one name, and one mod's in two modules, stay
/// separate components.
#[test]
fn own_types_of_one_name_stay_separate() {
    let mut app = game();
    let source = |n: u32| {
        format!(
            r#"
mod a {{
    #[derive(Component)]
    pub struct Mark {{
        pub n: u32,
    }}
}}

mod b {{
    #[derive(Component)]
    pub struct Mark {{
        pub n: u32,
    }}
}}

fn setup(mut commands: Commands) {{
    commands.spawn(a::Mark {{ n: {n} }});
    commands.spawn(b::Mark {{ n: {n} + 100 }});
}}

fn count(qa: Query<&a::Mark>, qb: Query<&b::Mark>) {{
    for m in &qa {{
        info!("{n} a {{}}", m.n);
    }}
    for m in &qb {{
        info!("{n} b {{}}", m.n);
    }}
}}

pub fn plugin(app: &mut App) {{
    app.add_systems(Startup, setup);
    app.add_systems(Update, count);
}}
"#
        )
    };
    load_as(&mut app, "one.ox", &source(1));
    load_as(&mut app, "two.ox", &source(2));
    logs(&mut app);
    app.update();
    let mut logs = logs(&mut app);
    logs.sort();
    assert_eq!(logs, ["1 a 1", "1 b 101", "2 a 2", "2 b 102"]);
}

/// A mod's own `mine::Hit` is its message: what it writes reaches its
/// reader of `mine::Hit`, not the game's `Hit` queue, and its reader of
/// the game's `Hit` reads only the game's. Its observer of
/// `Add<mine::Health>` runs when it adds its own, its observer of the
/// game's `Add<Health>` doesn't.
#[test]
fn a_mods_own_message_and_lifecycle_event_are_its_own() {
    let mut app = game();
    load_as(
        &mut app,
        "messages.ox",
        r#"
mod mine {
    #[derive(Message)]
    pub struct Hit {
        pub amount: f32,
    }

    #[derive(Component)]
    pub struct Health {
        pub hp: f32,
        pub hits: u32,
    }
}

fn setup(mut commands: Commands) {
    commands.spawn(mine::Health { hp: 1.0, hits: 0 });
}

fn added_own(add: On<Add<mine::Health>>) {
    info!("added own");
}

fn added_game(add: On<Add<Health>>) {
    info!("added game");
}

fn send(mut out: MessageWriter<mine::Hit>) {
    out.write(mine::Hit { amount: 5.0 });
}

fn read(mut own: MessageReader<mine::Hit>, mut game: MessageReader<Hit>) {
    for h in own.read() {
        info!("own {}", h.amount);
    }
    for h in game.read() {
        info!("game {}", h.amount);
    }
}

pub fn plugin(app: &mut App) {
    app.add_message::<mine::Hit>();
    app.add_observer(added_own);
    app.add_observer(added_game);
    app.add_systems(Startup, setup);
    app.add_systems(Update, (send, read).chain());
}
"#,
    );
    let logs_at_load = logs(&mut app);
    assert!(
        logs_at_load.contains(&"added own".to_owned()),
        "{logs_at_load:?}"
    );
    assert!(
        !logs_at_load.contains(&"added game".to_owned()),
        "{logs_at_load:?}"
    );

    app.world_mut()
        .resource_mut::<bevy_ecs::message::Messages<Hit>>()
        .clear();
    app.world_mut().write_message(Hit { amount: 1.0 });
    app.update();
    let mut seen = logs(&mut app);
    seen.sort();
    assert_eq!(seen, ["game 1", "own 5"]);
    let game_hits: Vec<f32> = app
        .world_mut()
        .resource_mut::<bevy_ecs::message::Messages<Hit>>()
        .drain()
        .map(|h| h.amount)
        .collect();
    assert_eq!(game_hits, [1.0]);
}
