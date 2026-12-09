// Sprites and the keyboard: Bevy's own types. The game exposes them with
// `app.expose_bevy_to_mods()`, and the mod uses them with Bevy's names:
// `Sprite::from_color`, `Camera2d`, `Text2d`, `ButtonInput<KeyCode>`.
use bevy::prelude::*;
// Bevy's 2D types, by their crates (the game's `bevy` has no renderer).
use bevy_camera::Camera2d;
use bevy_color::Color;
use bevy_input::ButtonInput;
use bevy_input::keyboard::KeyCode;
use bevy_sprite::{Sprite, Text2d};
use bevy_text::TextColor;
use bevy_transform::components::Transform;

#[derive(Component)]
struct Player;

#[derive(Component)]
struct Shot;

fn setup(mut commands: Commands) {
    commands.spawn(Camera2d);
    commands.spawn((
        Player,
        Sprite::from_color(Color::srgb(0.2, 0.6, 1.0), Vec2::new(40.0, 20.0)),
        Transform::from_xyz(0.0, -200.0, 0.0),
    ));
    commands.spawn((
        Text2d::new("Arrows move, Space fires"),
        TextColor(Color::WHITE),
        Transform::from_xyz(0.0, 250.0, 1.0),
    ));
}

fn steer(keys: Res<ButtonInput<KeyCode>>, mut players: Query<&mut Transform, With<Player>>) {
    for mut transform in &mut players {
        if keys.pressed(KeyCode::ArrowLeft) {
            transform.translation.x -= 10.0;
        }
        if keys.pressed(KeyCode::ArrowRight) {
            transform.translation.x += 10.0;
        }
    }
}

fn fire(
    mut commands: Commands,
    keys: Res<ButtonInput<KeyCode>>,
    players: Query<&Transform, With<Player>>,
) {
    if !keys.just_pressed(KeyCode::Space) {
        return;
    }
    for player in &players {
        commands.spawn((
            Shot,
            Sprite::from_color(Color::srgb(1.0, 0.9, 0.2), Vec2::new(6.0, 16.0)),
            Transform::from_xyz(player.translation.x, player.translation.y + 20.0, 0.0),
        ));
    }
}

fn fly(mut commands: Commands, mut shots: Query<(Entity, &mut Transform), With<Shot>>) {
    for (entity, mut transform) in &mut shots {
        transform.translation.y += 12.0;
        if transform.translation.y > 300.0 {
            commands.entity(entity).despawn();
        }
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, setup);
    app.add_systems(Update, (steer, fire, fly).chain());
}
