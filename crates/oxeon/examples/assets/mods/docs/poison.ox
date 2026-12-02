// poison.ox: from the Oxeon docs' practical examples. Every unit is
// poisoned for five seconds; the mod counts the damage as score.
use bevy::prelude::*;

use crate::{Health, Hit, Score};

#[derive(Component)]
struct Poisoned {
    per_sec: f32,
    left: f32,
}

#[derive(Resource, Default)]
struct Stats {
    total: f32,
}

/// Poison hurts for as long as it lasts, then wears off.
fn poison(
    time: Res<Time>,
    mut q: Query<(&mut Health, &mut Poisoned)>,
    mut hits: MessageWriter<Hit>,
) {
    let dt = time.delta_secs();
    for (mut hp, mut p) in &mut q {
        if p.left <= 0.0 {
            continue;
        }
        let damage = p.per_sec * dt;
        hp.current = (hp.current - damage).max(0.0);
        hits.write(Hit { damage });
        p.left -= dt;
    }
}

fn tally(mut hits: MessageReader<Hit>, mut stats: ResMut<Stats>, mut score: ResMut<Score>) {
    for hit in hits.read() {
        stats.total += hit.damage;
    }
    score.points = stats.total as u32;
}

// Every unit starts poisoned, for five seconds.
fn infect(mut commands: Commands, q: Query<Entity, (With<Health>, Without<Poisoned>)>) {
    for e in &q {
        commands.entity(e).insert(Poisoned {
            per_sec: 2.0,
            left: 5.0,
        });
    }
}

pub fn plugin(app: &mut App) {
    app.init_resource::<Stats>();
    app.add_systems(Startup, infect);
    app.add_systems(Update, (poison, tally).chain());
}
