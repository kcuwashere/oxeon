// A package two mods depend on (`tests/shared.rs`): its resource and its
// component are one for both, as for two Rust plugins using one crate.
use bevy::prelude::*;

#[derive(Resource, Default)]
pub struct Points {
    pub total: u32,
}

#[derive(Component)]
pub struct Hp(pub i32);
