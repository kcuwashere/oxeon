//! What differs between Bevy versions, for the versions this editor speaks
//! (`docs/EDITOR.md`: a small adapter per version). At level 0: Bevy 0.20.

/// The Bevy versions this editor can attach to, as `oxeon.hello` reports
/// them.
pub const SUPPORTED: &[&str] = &["0.20"];

/// BRP's error code for an entity that doesn't exist.
pub const ENTITY_NOT_FOUND: i64 = -23401;

/// BRP's error codes for a resource it can't reflect or find, and for one
/// the world doesn't have.
pub const RESOURCE_ERRORS: [i64; 2] = [-23501, -23502];

/// The type paths of Bevy's `Name` and `ChildOf`, as `world.entities`
/// reads them.
pub const NAME: &str = "bevy_ecs::name::Name";
pub const CHILD_OF: &str = "bevy_ecs::hierarchy::ChildOf";
/// Bevy's `Children`, which `world.spawn` refuses.
pub const CHILDREN: &str = "bevy_ecs::hierarchy::Children";

/// Bevy's own entities that are no part of a game's world, left out of
/// `world.entities` by the types they have: its resources, which Bevy 0.20
/// keeps as entities (`IsResource`), and its observers and registered
/// systems, which the companion marks (`Internal`: Bevy's own markers for
/// them aren't `Reflect`, so BRP can't filter by them).
pub const INTERNAL: &[&str] = &[
    "bevy_ecs::resource::IsResource",
    oxeon_editor_protocol::INTERNAL_TYPE_PATH,
];

/// The `without` filters `world.entities` tries in turn while the game's
/// BRP refuses one (a game that takes a type it doesn't register as an
/// error): [`INTERNAL`], then the companion's marker alone (which every
/// companion that has it registers), then none.
pub const FILTERS: &[&[&str]] = &[INTERNAL, &[oxeon_editor_protocol::INTERNAL_TYPE_PATH], &[]];

/// An entity's index and generation, from its bits: the order Bevy
/// displays entities in.
pub fn order(bits: u64) -> (u32, u32) {
    ((bits as u32) ^ u32::MAX, (bits >> 32) as u32)
}

/// An entity's bits (`Entity::to_bits`) from Bevy's display of it,
/// `<index>v<generation>`. Bevy 0.20 keeps the index as a `NonMaxU32`,
/// stored as `index ^ u32::MAX`, in the low 32 bits.
pub fn parse(display: &str) -> Option<u64> {
    let (index, generation) = display.split_once('v')?;
    let index: u32 = index.parse().ok()?;
    let generation: u32 = generation.parse().ok()?;
    if index == u32::MAX {
        return None;
    }
    Some(u64::from(index ^ u32::MAX) | (u64::from(generation) << 32))
}

/// Bevy's display of an entity, from its bits.
pub fn display(bits: u64) -> String {
    let (index, generation) = order(bits);
    format!("{index}v{generation}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entities_round_trip() {
        for display_form in ["0v0", "12v3", "4294967294v4294967295"] {
            assert_eq!(display(parse(display_form).unwrap()), display_form);
        }
        // Bevy 0.20: `Entity::from_raw_u32(0)` is `u32::MAX` in bits.
        assert_eq!(parse("0v0"), Some(u64::from(u32::MAX)));
        for bad in ["4294967295v0", "12", "v1", "12v", "-1v0", "12v0x"] {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }
}
