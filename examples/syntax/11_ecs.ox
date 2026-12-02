// ECS through Bevy's own API. `Health` comes from the game (`crate`, as it
// would if this file were a module of the game's Rust code); everything else
// is Bevy's or the mod's own.

use bevy::prelude::*;

use crate::Health;

#[derive(Component, Reflect, Default)]
#[reflect(Component)]
struct Regen {
    per_sec: f32,
}

#[derive(Component, Reflect)]
struct Orbit {
    radius: f32,
    speed: f32,
}

#[derive(Resource, Reflect, Default)]
struct ModSettings {
    regen_enabled: bool,
}

#[derive(Message)]
struct Healed {
    entity: Entity,
    amount: f32,
}

// Mod entry point: a plain `fn(&mut App)`, which Bevy accepts as a plugin.
// Compiled into the game, the same function is a Bevy plugin
// (`cargo run -p oxeon --example ecs -- --native`).
pub fn plugin(app: &mut App) {
    app.insert_resource(ModSettings {
        regen_enabled: true,
    });
    app.add_message::<Healed>()
        .add_systems(Startup, spawn_orbs)
        .add_systems(Update, (regen, orbit, log_heals).chain());
}

fn spawn_orbs(mut commands: Commands) {
    for i in 0..4 {
        commands.spawn((
            Transform::default(),
            Orbit {
                radius: 2.0 + i as f32,
                speed: 1.0,
            },
        ));
    }
    // A healer: the game's `Health`, and the mod's `Regen`.
    commands.spawn((Health(10.0), Regen { per_sec: 5.0 }));
}

// Each system's data access is derived from its parameter types, so Bevy
// can run mod systems in parallel with the game's.
fn regen(
    time: Res<Time>,
    settings: Res<ModSettings>,
    mut q: Query<(Entity, &mut Health, &Regen)>,
    mut healed: MessageWriter<Healed>,
) {
    if !settings.regen_enabled {
        return;
    }
    for (entity, mut hp, regen) in &mut q {
        let amount = regen.per_sec * time.delta_secs();
        hp.0 += amount;
        healed.write(Healed { entity, amount });
    }
}

fn orbit(time: Res<Time>, mut q: Query<(&mut Transform, &Orbit), Without<Regen>>) {
    let t = time.elapsed_secs();
    for (mut transform, orbit) in &mut q {
        transform.translation.x = (t * orbit.speed).cos() * orbit.radius;
        transform.translation.z = (t * orbit.speed).sin() * orbit.radius;
    }
}

fn log_heals(mut healed: MessageReader<Healed>) {
    for event in healed.read() {
        info!("healed {:?} by {}", event.entity, event.amount);
    }
}
