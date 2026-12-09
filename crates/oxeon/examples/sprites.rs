//! The game the `sprites.ox` mod runs in: Bevy's own `Sprite`, `Camera2d`,
//! `Text2d` and keyboard input, given to mods with `expose_bevy_to_mods`.
//! A script in the game presses keys; the mod moves a sprite and fires.
//!
//! ```sh
//! cargo run -p oxeon --example sprites
//! cargo run -p oxeon --example sprites -- --native
//! ```
//!
//! The mod is Rust too: with `--native` the game runs it compiled by rustc,
//! in place of the `.ox` file.
//!
//! This game has no window: with `DefaultPlugins` (and Bevy's `2d`
//! feature) the sprites are drawn and the keys are the player's.

use std::time::Duration;

use bevy_app::{
    App, AppExit, PostUpdate, PreUpdate, ScheduleRunnerPlugin, Startup, TaskPoolPlugin,
};
use bevy_asset::{AssetPlugin, AssetServer};
use bevy_camera::Camera2d;
use bevy_ecs::prelude::*;
use bevy_input::ButtonInput;
use bevy_input::keyboard::KeyCode;
use bevy_input::mouse::MouseButton;
use bevy_sprite::{Sprite, Text2d};
use bevy_text::TextColor;
use bevy_time::TimePlugin;
use bevy_transform::components::Transform;
use oxeon::prelude::*;

/// The mod, compiled by rustc as part of the game.
#[path = "assets/mods/sprites.ox"]
mod sprites_mod;

/// Frames since the mod started; `None` until it has.
#[derive(Resource)]
struct Frame(Option<u32>);

fn load_mod(mut commands: Commands, assets: Res<AssetServer>) {
    commands.spawn(OxeonMod(assets.load("mods/sprites.ox")));
}

/// Plays a player: holds Right for frames 1 to 3, and taps Space on
/// frames 2 and 5.
fn play(frame: Res<Frame>, mut keys: ResMut<ButtonInput<KeyCode>>) {
    let Some(n) = frame.0 else {
        return;
    };
    keys.release_all();
    keys.clear();
    if (1..=3).contains(&n) {
        keys.press(KeyCode::ArrowRight);
    }
    if n == 2 || n == 5 {
        keys.press(KeyCode::Space);
    }
}

/// Prints what happened to the mod, then what the mod made.
fn report(
    mut reports: MessageReader<ModReport>,
    mut frame: ResMut<Frame>,
    sprites: Query<&Transform, With<Sprite>>,
    texts: Query<&Text2d>,
    cameras: Query<(), With<Camera2d>>,
    mut exit: MessageWriter<AppExit>,
) {
    for report in reports.read() {
        println!("{report:?}");
        match report {
            ModReport::Loaded { .. } => frame.0 = Some(0),
            _ => {
                exit.write(AppExit::Success);
            }
        }
    }
    let Some(n) = frame.0.as_mut() else {
        return;
    };
    *n += 1;
    let mut xs: Vec<(f32, f32)> = sprites
        .iter()
        .map(|t| (t.translation.x, t.translation.y))
        .collect();
    xs.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let label: Vec<&str> = texts.iter().map(|t| t.0.as_str()).collect();
    println!(
        "frame {n}: {} camera, {label:?}, sprites {xs:?}",
        cameras.iter().count()
    );
    if *n == 6 {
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
    // What Bevy's plugins do in a game with a window.
    .register_type::<Transform>()
    .register_type::<Sprite>()
    .register_type::<Camera2d>()
    .register_type::<Text2d>()
    .register_type::<TextColor>()
    .init_resource::<ButtonInput<KeyCode>>()
    .init_resource::<ButtonInput<MouseButton>>()
    // The grant: Bevy's built-ins, for mods.
    .expose_bevy_to_mods()
    .insert_resource(Frame(native.then_some(0)))
    .add_systems(PreUpdate, play)
    .add_systems(PostUpdate, report);
    if native {
        app.add_plugins(sprites_mod::plugin);
    } else {
        app.add_systems(Startup, load_mod);
    }
    app.run()
}
