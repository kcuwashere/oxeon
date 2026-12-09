// Reads the game's terrain with its own methods. `Terrain` is a resource of
// the game's that the mod can't see into: it can only call the methods the
// game lends it, `height(x, y)` and `width()`, as it would on any `Res`.
use bevy::prelude::*;

use crate::{Probe, Terrain};

fn measure(terrain: Res<Terrain>, mut q: Query<&mut Probe>) {
    for mut probe in &mut q {
        // Probes outside the map read 0.
        if probe.x < terrain.width() {
            probe.reading = terrain.height(probe.x, probe.y);
        }
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Update, measure);
}
