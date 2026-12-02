// A component the mod defines itself, stored in the game's world.
use bevy::prelude::*;

use crate::Health;

#[derive(Component)]
struct Poisoned {
    per_frame: f32,
    frames: u32,
}

fn infect(mut commands: Commands, q: Query<Entity, (With<Health>, Without<Poisoned>)>) {
    for entity in &q {
        commands.entity(entity).insert(Poisoned {
            per_frame: 1.0,
            frames: 3,
        });
    }
}

fn tick(mut q: Query<(&mut Health, &mut Poisoned)>) {
    for (mut hp, mut poison) in &mut q {
        if poison.frames > 0 {
            hp.0 -= poison.per_frame;
            poison.frames -= 1;
        }
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Update, (infect, tick).chain());
}
