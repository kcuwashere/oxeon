//! The game the `panel.ox` mod runs in: Bevy UI's `Node`, `Text`,
//! `TextFont` and `Button`, and the button's press (`Activate`), given to
//! mods with `expose_bevy_to_mods`. A script in the game presses the buttons, as
//! Bevy's button does when it's clicked; the mod counts the presses.
//!
//! ```sh
//! cargo run -p oxeon --example panel
//! cargo run -p oxeon --example panel -- --native
//! ```
//!
//! The mod is Rust too: with `--native` the game runs it compiled by rustc,
//! in place of the `.ox` file.
//!
//! This game has no window: with `DefaultPlugins` (and Bevy's `ui`
//! feature) the panel is drawn and its buttons are clicked.

use std::time::Duration;

use bevy_app::{
    App, AppExit, PostUpdate, PreUpdate, ScheduleRunnerPlugin, Startup, TaskPoolPlugin,
};
use bevy_asset::{AssetPlugin, AssetServer};
use bevy_ecs::prelude::*;
use bevy_text::TextFont;
use bevy_time::TimePlugin;
use bevy_ui::widget::Text;
use bevy_ui::{BackgroundColor, BorderColor, Node, Val};
use bevy_ui_widgets::{Activate, Button};
use oxeon::prelude::*;

/// The mod, compiled by rustc as part of the game.
#[path = "assets/mods/panel.ox"]
mod panel_mod;

/// Frames since the mod started; `None` until it has.
#[derive(Resource)]
struct Frame(Option<u32>);

fn load_mod(mut commands: Commands, assets: Res<AssetServer>) {
    commands.spawn(OxeonMod(assets.load("mods/panel.ox")));
}

/// Plays a player: presses "Add" on frames 2 and 3, "Wide" on frame 4,
/// and on frame 5 the panel, which isn't a button.
fn play(
    frame: Res<Frame>,
    buttons: Query<(Entity, &Text), With<Button>>,
    panels: Query<Entity, (With<Node>, Without<Text>)>,
    mut commands: Commands,
) {
    let press = |label: &str| buttons.iter().find(|(_, t)| t.0 == label).map(|(e, _)| e);
    let target = match frame.0 {
        Some(2 | 3) => press("Add"),
        Some(4) => press("Wide"),
        Some(5) => panels.iter().next(),
        _ => None,
    };
    if let Some(entity) = target {
        commands.trigger(Activate { entity });
    }
}

/// Prints what happened to the mod, then the panel.
fn report(
    mut reports: MessageReader<ModReport>,
    mut frame: ResMut<Frame>,
    texts: Query<(&Text, Option<&Node>), Without<Button>>,
    buttons: Query<(&Text, &Node), With<Button>>,
    panels: Query<&Children, With<BackgroundColor>>,
    fonts: Query<(&Text, &TextFont)>,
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
    let mut lines: Vec<&str> = texts.iter().map(|(t, _)| t.0.as_str()).collect();
    lines.sort();
    let mut widths: Vec<(String, f32)> = buttons
        .iter()
        .map(|(t, node)| {
            let Val::Px(w) = node.width else {
                panic!("{:?}", node.width)
            };
            (t.0.clone(), w)
        })
        .collect();
    widths.sort_by(|a, b| a.0.cmp(&b.0));
    // The panel's children, in order, with the title's font size.
    let order: Vec<String> = panels
        .iter()
        .flat_map(|children| children.iter())
        .map(|child| match fonts.get(child) {
            Ok((text, font)) if font.font_size != TextFont::default().font_size => {
                format!("{} {:?}", text.0, font.font_size)
            }
            Ok((text, _)) => text.0.clone(),
            Err(_) => "?".to_owned(),
        })
        .collect();
    println!("frame {n}: {lines:?}, buttons {widths:?}, panel {order:?}");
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
    // What Bevy's UI plugin does in a game with a window.
    .register_type::<Node>()
    .register_type::<Text>()
    .register_type::<TextFont>()
    .register_type::<BackgroundColor>()
    .register_type::<BorderColor>()
    // The grant: Bevy's built-ins, for mods.
    .expose_bevy_to_mods()
    .insert_resource(Frame(native.then_some(0)))
    .add_systems(PreUpdate, play)
    .add_systems(PostUpdate, report);
    if native {
        app.add_plugins(panel_mod::plugin);
    } else {
        app.add_systems(Startup, load_mod);
    }
    app.run()
}
