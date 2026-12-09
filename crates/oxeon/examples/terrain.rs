//! The game the `terrain.ox` mod runs in: its mod reads the game's `Terrain` resource through the
//! methods the game lends it (`expose_method_to_mods`).
//!
//! ```sh
//! cargo run -p oxeon --example terrain
//! cargo run -p oxeon --example terrain -- --native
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

/// A probe the game places on the map. Mods see it as
/// `Probe { x: u32, y: u32, reading: u8 }`.
#[derive(Component, Reflect)]
#[reflect(Component)]
struct Probe {
    x: u32,
    y: u32,
    reading: u8,
}

/// The game's terrain. Mods can't see inside it (it isn't exposed as data):
/// they call the methods the game lends them, which run on a copy of it, so
/// it must be `Clone`.
#[derive(Resource, Reflect, Clone)]
struct Terrain {
    heights: Vec<u8>,
    width: u32,
}

impl Terrain {
    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self, x: u32, y: u32) -> u8 {
        self.heights[(y * self.width + x) as usize]
    }
}

/// The mod, compiled by rustc as part of the game.
#[path = "assets/mods/terrain.ox"]
mod terrain_mod;

/// Frames since the mod started; `None` until it has.
#[derive(Resource)]
struct Frame(Option<u32>);

fn setup(mut commands: Commands) {
    for (x, y) in [(0, 0), (2, 1), (9, 0)] {
        commands.spawn(Probe { x, y, reading: 0 });
    }
}

fn load_mod(mut commands: Commands, assets: Res<AssetServer>) {
    commands.spawn(OxeonMod(assets.load("mods/terrain.ox")));
}

/// Prints what happened to the mod, then what each probe reads.
fn report(
    mut reports: MessageReader<ModReport>,
    mut frame: ResMut<Frame>,
    q: Query<&Probe>,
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
    let mut readings: Vec<(u32, u32, u8)> = q.iter().map(|p| (p.x, p.y, p.reading)).collect();
    readings.sort();
    println!("frame {n}: readings {readings:?}");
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
    .insert_resource(Terrain {
        heights: vec![3, 1, 4, 1, 5, 9, 2, 6],
        width: 4,
    })
    .expose_to_mods::<Probe>()
    .expose_method_to_mods("width", &[], |t: &Terrain| t.width())
    .expose_method_to_mods("height", &["x", "y"], |t: &Terrain, x: u32, y: u32| {
        t.height(x, y)
    })
    .insert_resource(Frame(native.then_some(0)))
    .add_systems(Startup, setup)
    .add_systems(PostUpdate, report);
    if native {
        app.add_plugins(terrain_mod::plugin);
    } else {
        app.add_systems(Startup, load_mod);
    }
    app.run()
}
