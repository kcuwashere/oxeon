// Heals by health tier: an enum and `match` inside a mod system.
use bevy::prelude::*;

use crate::Health;

enum Tier {
    Low,
    Mid(f32),
    High { cap: f32 },
}

fn tier(hp: f32) -> Tier {
    if hp < 5.0 {
        Tier::Low
    } else if hp < 50.0 {
        Tier::Mid(2.0)
    } else {
        Tier::High { cap: 100.0 }
    }
}

fn heal(mut q: Query<&mut Health>) {
    for mut hp in &mut q {
        match tier(hp.0) {
            Tier::Low => hp.0 = 5.0,
            Tier::Mid(factor) => hp.0 *= factor,
            Tier::High { cap } => {
                if hp.0 > cap {
                    hp.0 = cap;
                }
            }
        }
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Update, heal);
}
