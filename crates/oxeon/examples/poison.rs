//! The game the `poison.ox` mod runs in: its mod poisons every entity with a component of its own, `Poisoned`, stored in the game's world.
//!
//! ```sh
//! cargo run -p oxeon --example poison
//! cargo run -p oxeon --example poison -- --native
//! ```
//!
//! The mod is Rust too: with `--native` the game runs it compiled by rustc,
//! in place of the `.ox` file.

use std::time::Duration;

use bevy_app::{App, AppExit, PostUpdate, ScheduleRunnerPlugin, Startup, TaskPoolPlugin};
use bevy_asset::{AssetPlugin, AssetServer};
use bevy_ecs::prelude::*;
use bevy_reflect::Reflect;
use bevy_time::TimePlugin;
use oxeon::prelude::*;

/// The game's health component. Mods see it as `Health(f32)`.
#[derive(Component, Reflect)]
#[reflect(Component)]
struct Health(f32);

/// The mod, compiled by rustc as part of the game.
#[path = "assets/mods/poison.ox"]
mod poison_mod;

/// Frames since the mod started; `None` until it has.
#[derive(Resource)]
struct Frame(Option<u32>);

fn setup(mut commands: Commands) {
    commands.spawn(Health(10.0));
    commands.spawn(Health(2.0));
}

fn load_mod(mut commands: Commands, assets: Res<AssetServer>) {
    commands.spawn(OxeonMod(assets.load("mods/poison.ox")));
}

/// Prints what happened to the mod, then everyone's health for a few frames.
fn report(
    mut reports: MessageReader<ModReport>,
    mut frame: ResMut<Frame>,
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
    .expose_to_mods::<Health>()
    .insert_resource(Frame(native.then_some(0)))
    .add_systems(Startup, setup)
    .add_systems(PostUpdate, report);
    if native {
        app.add_plugins(poison_mod::plugin);
    } else {
        app.add_systems(Startup, load_mod);
    }
    app.run()
}
