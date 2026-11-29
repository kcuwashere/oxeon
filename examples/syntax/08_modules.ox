// Modules, visibility and imports.

mod combat {
    pub mod damage {
        pub fn apply(health: f32, amount: f32) -> f32 {
            (health - amount).max(0.0)
        }

        pub(crate) fn internal_only() {}
        fn private_helper() {}
    }

    pub use damage::apply;
}

mod util;  // loads util.ox from the mod's directory

use combat::damage::{self, apply as apply_damage};
use std::collections::{HashMap, HashSet};
use crate::combat::*;

fn uses() {
    let hp = apply_damage(100.0, 25.0);
    let again = damage::apply(hp, 5.0);
    let lookup: HashMap<String, u32> = HashMap::new();
}
