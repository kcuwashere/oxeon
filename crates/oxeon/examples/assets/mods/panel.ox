// A panel with buttons: Bevy UI's own types. The game exposes them with
// `app.expose_bevy_to_mods()`; the mod builds the panel (its children with
// `children!` and `with_children`), hears each button's presses (Bevy's
// `Activate`) with an observer, and finds the pressed node by its entity
// with `Query::get_mut`.
use bevy::prelude::*;
// Bevy UI's types, by their crates (the game's `bevy` has no renderer).
use bevy_color::Color;
use bevy_text::TextFont;
use bevy_ui::widget::Text;
use bevy_ui::{BackgroundColor, FlexDirection, Node, UiRect, Val, px};
use bevy_ui_widgets::{Activate, Button};

/// The text that counts presses.
#[derive(Component)]
struct Count;

/// The text each observer writes in, in the order Bevy runs them.
#[derive(Component)]
struct Trail;

fn setup(mut commands: Commands) {
    commands
        .spawn((
            Node {
                flex_direction: FlexDirection::Column,
                padding: UiRect::all(px(8)),
                row_gap: px(4),
                ..default()
            },
            BackgroundColor(Color::srgb(0.1, 0.1, 0.15)),
            // The panel's title and counters, spawned under it.
            children![
                (Text::new("Presses"), TextFont::from_font_size(20.0)),
                (Count, Text::new("0")),
                (Trail, Text::new("")),
            ],
        ))
        .with_children(|panel| {
            // The buttons, each with its own observer.
            panel
                .spawn((
                    Button,
                    Node {
                        width: px(80),
                        ..default()
                    },
                    Text::new("Add"),
                ))
                .observe(on_press);
            panel
                .spawn((
                    Button,
                    Node {
                        width: px(120),
                        ..default()
                    },
                    Text::new("Wide"),
                ))
                .observe(on_press);
        });
}

/// A press of one of the panel's buttons: count it, and widen the button.
fn on_press(
    press: On<Activate>,
    mut buttons: Query<&mut Node, With<Button>>,
    mut counts: Query<&mut Text, (With<Count>, Without<Trail>)>,
    mut trails: Query<&mut Text, With<Trail>>,
) {
    let Ok(mut node) = buttons.get_mut(press.entity) else {
        return;
    };
    let Val::Px(width) = node.width else {
        return;
    };
    node.width = Val::Px(width + 10.0);
    for mut text in &mut counts {
        let n: u32 = text.parse().unwrap_or(0);
        **text = format!("{}", n + 1);
    }
    for mut text in &mut trails {
        text.push_str(&format!("{} ", width));
    }
}

/// Every press, of a button or not.
fn any_press(
    press: On<Activate>,
    buttons: Query<&Button>,
    mut trails: Query<&mut Text, With<Trail>>,
) {
    let what = if buttons.get(press.entity).is_ok() {
        "button"
    } else {
        "other"
    };
    for mut text in &mut trails {
        text.push_str(&format!("{} ", what));
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, setup).add_observer(any_press);
}
