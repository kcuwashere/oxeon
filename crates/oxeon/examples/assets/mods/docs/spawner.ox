// spawner.ox: from the Oxeon docs' practical examples.
use bevy::prelude::*;

use crate::{Health, Regen};

#[derive(Resource, Default)]
struct Spawner {
    wait: f32,
    spawned: u32,
}

#[derive(Component)]
struct Minion;

fn spawn(time: Res<Time>, mut spawner: ResMut<Spawner>, mut commands: Commands) {
    spawner.wait -= time.delta_secs();
    if spawner.wait > 0.0 || spawner.spawned >= 10 {
        return;
    }
    spawner.wait = 3.0;
    spawner.spawned += 1;
    let max = rand::random_range(20.0..40.0f32);
    commands.spawn((Health { current: max, max }, Regen { per_sec: 1.0 }, Minion));
    info!("minion {} spawned with {max:.0} health", spawner.spawned);
}

pub fn plugin(app: &mut App) {
    app.init_resource::<Spawner>();
    app.add_systems(Update, spawn);
}
