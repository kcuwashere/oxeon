//! The editor in a window ([`crate::window_app`]): Bevy's default plugins
//! (the window, the renderer, UI with its widgets, input and picking, so a
//! click on a plugin's button is its `Activate`), a camera for the UI, and
//! the centre's first line saying how to start. What the start refuses or
//! reports shows in the centre too, as a window may have no terminal.

use bevy::DefaultPlugins;
use bevy::app::PluginGroup;
use bevy::camera::Camera2d;
use bevy::window::{CursorIcon, PrimaryWindow, SystemCursorIcon, Window, WindowPlugin};
use bevy_app::{App, Update};
use bevy_ecs::message::{MessageCursor, Messages};
use bevy_ecs::prelude::*;
use oxeon::{HiddenFromMods, ModReport};

use crate::PluginRefused;
use crate::command_line::push;
use crate::mouse::Mouse;
use crate::theme::Styled;

/// The window's title.
pub const TITLE: &str = "Oxeon editor";

/// The centre's first line.
pub const HINT: &str = "Type : and a command, then Enter; :help lists the commands.";

/// Bevy's plugins for a window, in place of the headless app's.
pub(crate) fn plugins(app: &mut App) {
    app.add_plugins(DefaultPlugins.set(WindowPlugin {
        primary_window: Some(Window {
            title: TITLE.to_owned(),
            ..Window::default()
        }),
        ..WindowPlugin::default()
    }));
}

/// The camera the UI draws with, the hint, and the start's reports.
pub(crate) fn add(app: &mut App) {
    let world = app.world_mut();
    world.spawn((Camera2d, HiddenFromMods));
    push(world, vec![(HINT.to_owned(), Styled::Typed)]);
    app.add_systems(Update, (report, cursor_icon));
}

/// Refused plugins, compile errors and failures, as lines of the centre
/// (as `oxeon-editor` prints them on standard error).
fn report(
    world: &mut World,
    mut refused: Local<MessageCursor<PluginRefused>>,
    mut reports: Local<MessageCursor<ModReport>>,
) {
    let mut lines = Vec::new();
    for PluginRefused { plugin, error } in refused.read(world.resource::<Messages<PluginRefused>>())
    {
        lines.push(match plugin {
            Some(name) => format!(
                "error[{}]: plugin `{name}` isn't loaded: {}",
                error.code, error.message
            ),
            None => format!("error[{}]: {}", error.code, error.message),
        });
    }
    for report in reports.read(world.resource::<Messages<ModReport>>()) {
        match report {
            ModReport::Loaded { .. } => {}
            ModReport::CompileFailed { name, errors, .. } => {
                lines.push(format!("error: plugin `{name}` doesn't compile"));
                for error in errors {
                    lines.extend(error.to_string().lines().map(str::to_owned));
                }
            }
            ModReport::Failed(failure) => lines.push(format!(
                "error: plugin `{}`: `{}` failed: {}",
                failure.name, failure.system, failure.error
            )),
        }
    }
    if !lines.is_empty() {
        push(
            world,
            lines.into_iter().map(|l| (l, Styled::Error)).collect(),
        );
    }
}

/// A resize cursor over a splitter and while one is dragged.
fn cursor_icon(
    mouse: Res<Mouse>,
    windows: Query<(Entity, Option<&CursorIcon>), With<PrimaryWindow>>,
    mut commands: Commands,
) {
    let icon = match mouse.splitter {
        None => SystemCursorIcon::Default,
        Some(oxeon_editor::Dock::Bottom) => SystemCursorIcon::NsResize,
        Some(_) => SystemCursorIcon::EwResize,
    };
    let icon = CursorIcon::System(icon);
    for (window, now) in &windows {
        if now != Some(&icon) {
            commands.entity(window).insert(icon.clone());
        }
    }
}
