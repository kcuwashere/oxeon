//! The game the `badges.ox` mod runs in: its mod spawns a badge holding a
//! `Handle<Picture>` it loads with `AssetServer`, then swaps it for another.
//!
//! ```sh
//! cargo run -p oxeon --example badges
//! cargo run -p oxeon --example badges -- --native
//! ```
//!
//! The mod is Rust too: with `--native` the game runs it compiled by rustc,
//! in place of the `.ox` file.

use std::time::Duration;

use bevy_app::{App, AppExit, PostUpdate, ScheduleRunnerPlugin, Startup, TaskPoolPlugin};
use bevy_asset::{Asset, AssetApp, AssetPlugin, AssetServer, Handle};
use bevy_ecs::prelude::*;
use bevy_reflect::{Reflect, TypePath};
use bevy_time::TimePlugin;
use oxeon::prelude::*;

/// An asset of the game's. It has no loader here: only the handles and their
/// paths matter.
#[derive(Asset, TypePath)]
struct Picture;

/// The game's badge component. Mods see it as `Badge { picture:
/// Handle<Picture>, swaps: u32 }`; the `assets` capability (on by default)
/// lets them load pictures for it.
#[derive(Component, Reflect)]
#[reflect(Component)]
struct Badge {
    picture: Handle<Picture>,
    swaps: u32,
}

/// The mod, compiled by rustc as part of the game.
#[path = "assets/mods/badges.ox"]
mod badges_mod;

/// Frames since the mod started; `None` until it has.
#[derive(Resource)]
struct Frame(Option<u32>);

fn load_mod(mut commands: Commands, assets: Res<AssetServer>) {
    commands.spawn(OxeonMod(assets.load("mods/badges.ox")));
}

/// Prints what happened to the mod, then each badge's picture path.
fn report(
    mut reports: MessageReader<ModReport>,
    mut frame: ResMut<Frame>,
    assets: Res<AssetServer>,
    q: Query<&Badge>,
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
    let pictures: Vec<String> = q
        .iter()
        .map(|b| {
            let path = assets.get_path(b.picture.id());
            path.map_or("none".to_owned(), |p| p.path().display().to_string())
        })
        .collect();
    println!("frame {n}: pictures {pictures:?}");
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
    .init_asset::<Picture>()
    .expose_to_mods::<Badge>()
    .insert_resource(Frame(native.then_some(0)))
    .add_systems(PostUpdate, report);
    if native {
        app.add_plugins(badges_mod::plugin);
    } else {
        app.add_systems(Startup, load_mod);
    }
    app.run()
}
