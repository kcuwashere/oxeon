//! The game the `11_ecs.ox` syntax example runs in: it exposes `Health` and
//! Bevy's `Transform`, and the mod adds its own components, resource,
//! message and systems.
//!
//! ```sh
//! cargo run -p oxeon --example ecs
//! cargo run -p oxeon --example ecs -- --native
//! ```
//!
//! The mod is Rust too: with `--native` the game runs it compiled by rustc,
//! in place of the `.ox` file.

use std::time::Duration;

use bevy_app::{
    App, AppExit, PostUpdate, PreStartup, ScheduleRunnerPlugin, Startup, TaskPoolPlugin,
};
use bevy_asset::{AssetPlugin, AssetServer};
use bevy_ecs::prelude::*;
use bevy_reflect::Reflect;
use bevy_time::TimePlugin;
use bevy_transform::components::Transform;
use oxeon::prelude::*;

/// The game's health component. Mods see it as `Health(f32)`.
#[derive(Component, Reflect)]
#[reflect(Component)]
struct Health(f32);

/// The mod, compiled by rustc as part of the game.
#[path = "../../../examples/syntax/11_ecs.ox"]
mod ecs_mod;

/// Frames since the mod started; `None` until it has.
#[derive(Resource)]
struct Frame(Option<u32>);

fn setup(mut commands: Commands) {
    commands.spawn((Health(50.0), Transform::default()));
}

fn load_mod(mut commands: Commands, assets: Res<AssetServer>) {
    commands.spawn(OxeonMod(assets.load("11_ecs.ox")));
}

/// Prints what happened to the mod and what it logged, then where the
/// entities it spawned are, for a few frames.
fn report(
    mut reports: MessageReader<ModReport>,
    mut logs: MessageReader<ModLog>,
    mut frame: ResMut<Frame>,
    q: Query<&Transform>,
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
    for log in logs.read() {
        println!("  {}", log.text);
    }
    let Some(n) = frame.0.as_mut() else {
        return;
    };
    *n += 1;
    // By position: Bevy doesn't say in which order a query visits entities
    // of different archetypes.
    let mut ts: Vec<&Transform> = q.iter().collect();
    ts.sort_by(|a, b| a.translation.x.total_cmp(&b.translation.x));
    let xs: Vec<String> = ts
        .iter()
        .map(|t| format!("({:.1}, {:.1})", t.translation.x, t.translation.z))
        .collect();
    println!("frame {n}: {}", xs.join(" "));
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
            // The syntax examples, at the top of the repository.
            file_path: "../../examples/syntax".into(),
            ..Default::default()
        },
        OxeonPlugin::default(),
    ))
    .expose_to_mods::<Health>()
    .expose_to_mods::<Transform>()
    .insert_resource(Frame(native.then_some(0)))
    // Before the mod's `Startup` systems, either way the mod runs.
    .add_systems(PreStartup, setup)
    .add_systems(PostUpdate, report);
    if native {
        app.add_plugins(ecs_mod::plugin);
    } else {
        app.add_systems(Startup, load_mod);
    }
    app.run()
}
