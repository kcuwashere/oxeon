//! The game the Oxeon documentation (oxeon.dev/docs/) uses in its examples:
//! units with `Health` and `Regen`, a `Score` resource, `Hit` messages and
//! `Defeated` events,
//! and the mods from the docs' practical examples
//! (`examples/assets/mods/docs/`). It runs headless for a few seconds of
//! game time and prints what the mods did.
//!
//! ```sh
//! cargo run -p oxeon --example docs_game                      # every docs mod
//! cargo run -p oxeon --example docs_game -- mods/docs/spawner.ox
//! cargo run -p oxeon --example docs_game -- --native         # every docs mod, compiled by rustc
//! ```

use std::time::Duration;

use bevy_app::{App, AppExit, Plugin, PreStartup, ScheduleRunnerPlugin, TaskPoolPlugin, Update};
use bevy_asset::{AssetPlugin, AssetServer};
use bevy_ecs::prelude::*;
use bevy_log::LogPlugin;
use bevy_reflect::Reflect;
use bevy_time::{TimePlugin, TimeUpdateStrategy};
use oxeon::prelude::*;

// ANCHOR: types
/// How healthy a unit is.
#[derive(Component, Reflect)]
#[reflect(Component)]
pub struct Health {
    pub current: f32,
    pub max: f32,
}

/// How fast a unit heals, per second.
#[derive(Component, Reflect)]
#[reflect(Component)]
pub struct Regen {
    pub per_sec: f32,
}

/// The player's score.
#[derive(Resource, Reflect, Default)]
#[reflect(Resource)]
pub struct Score {
    pub points: u32,
}

/// Damage dealt to something.
#[derive(Message, Reflect, Clone)]
pub struct Hit {
    pub damage: f32,
}

/// A unit was defeated: an event, which mods' observers get.
#[derive(Event, Reflect, Clone)]
pub struct Defeated {
    pub points: u32,
}
// ANCHOR_END: types

/// A picture, an asset of the game's (for the docs' examples of handles).
#[derive(bevy_asset::Asset, bevy_reflect::TypePath)]
pub struct Picture;

/// A unit's badge: a handle to its picture.
#[derive(Component, Reflect)]
#[reflect(Component)]
pub struct Badge {
    pub picture: bevy_asset::Handle<Picture>,
}

// ANCHOR: plugin
/// Oxeon, and what mods may see: two components, a resource, a message and
/// an event.
pub struct ModApi;

impl Plugin for ModApi {
    fn build(&self, app: &mut App) {
        app.add_plugins(OxeonPlugin::default())
            .expose_to_mods::<Health>()
            .expose_to_mods::<Regen>()
            .expose_to_mods::<Score>()
            .init_resource::<Score>()
            .add_message::<Hit>()
            .expose_message_to_mods::<Hit>()
            .expose_event_to_mods::<Defeated>();
    }
}
// ANCHOR_END: plugin

/// The docs' practical example mods, under `examples/assets/`.
pub const DOCS_MODS: &[&str] = &[
    "mods/docs/regen.ox",
    "mods/docs/spawner.ox",
    "mods/docs/poison.ox",
];

#[path = "assets/mods/docs/poison.ox"]
mod poison_mod;
/// The same mods, compiled by rustc as part of the game.
#[path = "assets/mods/docs/regen.ox"]
mod regen_mod;
#[path = "assets/mods/docs/spawner.ox"]
mod spawner_mod;

#[derive(Resource)]
struct ModsToLoad(Vec<String>);

// ANCHOR: load
/// Spawns some units, and loads the mods: each `OxeonMod` is a `.ox` asset
/// the plugin compiles and runs.
fn setup(mut commands: Commands, assets: Res<AssetServer>, mods: Res<ModsToLoad>) {
    commands.spawn((
        Health {
            current: 10.0,
            max: 100.0,
        },
        Regen { per_sec: 5.0 },
    ));
    commands.spawn(Health {
        current: 40.0,
        max: 40.0,
    });
    for path in &mods.0 {
        commands.spawn(OxeonMod(assets.load(path.clone())));
    }
}
// ANCHOR_END: load

/// Reports what each mod did, and stops after five seconds of game time.
fn report(
    mut reports: MessageReader<ModReport>,
    time: Res<bevy_time::Time>,
    score: Res<Score>,
    units: Query<&Health>,
    mut exit: MessageWriter<AppExit>,
) {
    for report in reports.read() {
        println!("{report:?}");
    }
    if time.elapsed_secs() >= 5.0 {
        for hp in &units {
            println!("unit: {:.1} / {:.1}", hp.current, hp.max);
        }
        println!("score: {}", score.points);
        exit.write(AppExit::Success);
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let native = args.iter().any(|a| a == "--native");
    let mods = if native {
        Vec::new()
    } else if args.is_empty() {
        DOCS_MODS.iter().map(|m| m.to_string()).collect()
    } else {
        args
    };
    let mut app = App::new();
    app.add_plugins((
        TaskPoolPlugin::default(),
        TimePlugin,
        ScheduleRunnerPlugin::run_loop(Duration::from_millis(16)),
        AssetPlugin {
            file_path: format!("{}/examples/assets", env!("CARGO_MANIFEST_DIR")),
            ..Default::default()
        },
        LogPlugin::default(),
        ModApi,
    ))
    .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(
        16,
    )))
    .insert_resource(ModsToLoad(mods))
    // Before the mods' own `Startup` systems when they're compiled in
    // (`--native`): a mod's run when it loads, after the game's.
    .add_systems(PreStartup, setup)
    .add_systems(Update, report);
    if native {
        app.add_plugins((regen_mod::plugin, spawner_mod::plugin, poison_mod::plugin));
    }
    app.run();
}
