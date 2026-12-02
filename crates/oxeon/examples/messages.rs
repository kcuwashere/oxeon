//! The game the `messages.ox` mod runs in: the game sends a `Hit` every frame; its mod applies them, and reports kills back with a `Scored` message.
//!
//! ```sh
//! cargo run -p oxeon --example messages
//! cargo run -p oxeon --example messages -- --native
//! ```
//!
//! The mod is Rust too: with `--native` the game runs it compiled by rustc,
//! in place of the `.ox` file.

use std::time::Duration;

use bevy_app::{App, AppExit, PostUpdate, ScheduleRunnerPlugin, Startup, TaskPoolPlugin, Update};
use bevy_asset::{AssetPlugin, AssetServer};
use bevy_ecs::prelude::*;
use bevy_reflect::Reflect;
use bevy_time::TimePlugin;
use oxeon::prelude::*;

/// The game's health component. Mods see it as `Health(f32)`.
#[derive(Component, Reflect)]
#[reflect(Component)]
struct Health(f32);

#[derive(Resource, Reflect, Default, Debug)]
#[reflect(Resource)]
struct Score {
    changed: u32,
    added: u32,
}

#[derive(Message, Reflect, Clone)]
struct Hit {
    damage: f32,
}

#[derive(Message, Reflect, Clone, Debug)]
struct Scored {
    total: u32,
}

/// Every frame, something gets hit.
fn attack(mut hits: MessageWriter<Hit>) {
    hits.write(Hit { damage: 5.0 });
}

/// The mod, compiled by rustc as part of the game.
#[path = "assets/mods/messages.ox"]
mod messages_mod;

/// Frames since the mod started; `None` until it has.
#[derive(Resource)]
struct Frame(Option<u32>);

fn setup(mut commands: Commands) {
    commands.spawn(Health(12.0));
    commands.spawn(Health(4.0));
}

fn load_mod(mut commands: Commands, assets: Res<AssetServer>) {
    commands.spawn(OxeonMod(assets.load("mods/messages.ox")));
}

/// Prints what happened to the mod, then everyone's health and the mod's `Scored` messages for a few frames.
fn report(
    mut reports: MessageReader<ModReport>,
    mut frame: ResMut<Frame>,
    mut scored: MessageReader<Scored>,
    q: Query<&Health>,
    mut exit: MessageWriter<AppExit>,
) {
    for report in reports.read() {
        println!("{report:?}");
        match report {
            ModReport::Loaded { .. } => frame.0 = Some(0),
            // It didn't compile, or it stopped.
            _ => {
                exit.write(AppExit::Success);
            }
        }
    }
    let Some(n) = frame.0.as_mut() else {
        return;
    };
    *n += 1;
    let mut hps: Vec<f32> = q.iter().map(|hp| hp.0).collect();
    hps.sort_by(f32::total_cmp);
    println!("frame {n}: health {hps:?}");
    for s in scored.read() {
        println!("  {s:?}");
    }
    if *n == 3 {
        exit.write(AppExit::Success);
    }
}

fn main() -> AppExit {
    let native = std::env::args().any(|a| a == "--native");
    let mut app = App::new();
    app.add_plugins((
        TaskPoolPlugin::default(),
        TimePlugin,
        ScheduleRunnerPlugin::run_loop(Duration::from_millis(10)),
        AssetPlugin {
            file_path: "examples/assets".into(),
            ..Default::default()
        },
        OxeonPlugin::default(),
    ))
    .init_resource::<Score>()
    .add_message::<Hit>()
    .add_message::<Scored>()
    .expose_to_mods::<Health>()
    .expose_to_mods::<Score>()
    .expose_message_to_mods::<Hit>()
    .expose_message_to_mods::<Scored>()
    .add_systems(Update, attack)
    .insert_resource(Frame(native.then_some(0)))
    .add_systems(Startup, setup)
    .add_systems(PostUpdate, report);
    if native {
        app.add_plugins(messages_mod::plugin);
    } else {
        app.add_systems(Startup, load_mod);
    }
    app.run()
}
