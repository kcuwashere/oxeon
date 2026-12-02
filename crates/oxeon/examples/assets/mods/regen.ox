// Regenerates health over time. `Health` and `Regen` come from the game,
// `Time` from Bevy; edit the rate and run the demo again (or use
// `--features hot-reload` and edit it while the demo runs).
use bevy::prelude::*;

use crate::{Health, Regen};

fn regen(time: Res<Time>, mut q: Query<(&mut Health, &Regen)>) {
    for (mut hp, regen) in &mut q {
        if hp.current < hp.max {
            hp.current += regen.per_sec * time.delta_secs();
            if hp.current > hp.max {
                hp.current = hp.max;
            }
        }
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Update, regen);
}
