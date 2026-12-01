//! The game the `11_ecs.ox` syntax example runs in: it exposes `Health` and
//! Bevy's `Transform`, and the mod adds its own components, resource,
//! message and systems.
//!
//! ```sh
//! cargo run -p oxeon --example ecs
//! ```

use std::time::Duration;

use bevy_app::{App, AppExit, PostUpdate, ScheduleRunnerPlugin, Startup, TaskPoolPlugin};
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

fn setup(mut commands: Commands, assets: Res<AssetServer>) {
    commands.spawn((Health(50.0), Transform::default()));
    commands.spawn(OxeonMod(assets.load("11_ecs.ox")));
}

/// Prints what happened to the mod and what it logged, then where the
/// entities it spawned are, for a few frames.
fn report(
    mut reports: MessageReader<ModReport>,
    mut logs: MessageReader<ModLog>,
    mut frame: Local<Option<u32>>,
    q: Query<&Transform>,
    mut exit: MessageWriter<AppExit>,
) {
    for report in reports.read() {
        println!("{report:?}");
        match report {
            ModReport::Loaded { .. } => *frame = Some(0),
            // It didn't compile, or it stopped.
            _ => {
                exit.write(AppExit::Success);
            }
        }
    }
    for log in logs.read() {
        println!("  {}", log.text);
    }
    let Some(n) = frame.as_mut() else {
        return;
    };
    *n += 1;
    let xs: Vec<String> = q
        .iter()
        .map(|t| format!("({:.1}, {:.1})", t.translation.x, t.translation.z))
        .collect();
    println!("frame {n}: {}", xs.join(" "));
    if *n == 3 {
        exit.write(AppExit::Success);
    }
}

fn main() -> AppExit {
    App::new()
        .add_plugins((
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
        .add_systems(Startup, setup)
        .add_systems(PostUpdate, report)
        .run()
}
