// Spawns, damages and despawns entities: `Commands`, query filters and
// `Entity`.
use bevy::prelude::*;

use crate::{Health, Regen};

fn spawn_wave(mut commands: Commands) {
    commands.spawn((Health(3.0), Regen { per_sec: 0.0 }));
    commands.spawn(Health(1.0)).insert(Regen { per_sec: 5.0 });
    commands.spawn(Health(2.0));
}

// Everything that doesn't regenerate loses health.
fn poison(mut q: Query<&mut Health, Without<Regen>>) {
    for mut hp in &mut q {
        hp.0 -= 1.0;
    }
}

fn reap(mut commands: Commands, q: Query<(Entity, &Health)>) {
    for (entity, hp) in &q {
        if hp.0 <= 0.0 {
            commands.entity(entity).despawn();
        }
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, spawn_wave);
    app.add_systems(Update, (poison, reap).chain());
}
