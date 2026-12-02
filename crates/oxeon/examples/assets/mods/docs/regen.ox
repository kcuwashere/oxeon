// regen.ox: from the Oxeon docs' practical examples.
use bevy::prelude::*;

use crate::{Health, Regen};

fn regen(time: Res<Time>, mut q: Query<(&mut Health, &Regen)>) {
    for (mut hp, regen) in &mut q {
        let missing = hp.max - hp.current;
        if missing <= 0.0 {
            continue;
        }
        // Twice as fast below a quarter of the maximum.
        let rate = if hp.current < hp.max * 0.25 {
            regen.per_sec * 2.0
        } else {
            regen.per_sec
        };
        hp.current = (hp.current + rate * time.delta_secs()).min(hp.max);
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Update, regen);
}
