//! Entities out of mods' reach: the host's own ([`HiddenFromMods`]) and
//! one mod's ([`OwnedByMod`]), as the editor keeps its frame and each
//! plugin's panel (docs/editor/API.md, "UI"). Checking costs a walk up
//! the hierarchy per command on an entity that existed before the call.

use bevy_ecs::hierarchy::ChildOf;
use bevy_ecs::prelude::*;
use oxeon_runtime::{HostCall, PROVISIONAL};

use crate::bridge::LoadedMod;
use crate::components::ComponentRef;

/// An entity no mod sees or changes: mods' queries skip it, and a mod's
/// call whose commands insert on it, despawn it, observe it or put an
/// entity under it is refused before any of them applies (a failure, as
/// [`crate::ModReport::Failed`] reports). Its descendants are out of reach
/// too, down to an [`OwnedByMod`] entity; the host marks each one it wants
/// hidden from queries.
#[derive(Component, Clone, Copy, Debug, Default)]
pub struct HiddenFromMods;

/// An entity the host keeps for one mod (by its name: its
/// [`crate::OxeonSource`]'s `name`, or its asset path): that mod may put
/// entities under it, insert on it (but `ChildOf`: the host places it) and
/// observe it, and do anything to what's under it; it can't despawn it.
/// Other mods can do none of these, to it or to anything under it. Their
/// queries still see them (as the game's world is shared).
#[derive(Component, Clone, Debug, PartialEq, Eq)]
pub struct OwnedByMod(pub String);

/// Whose an entity is, by its nearest marked ancestor (itself included).
enum Reach<'w> {
    /// Nobody's: every mod's, as the game's world is.
    Free,
    /// The host's ([`HiddenFromMods`]).
    Host,
    /// A mod's: the [`OwnedByMod`] entity itself (`root`) or under it.
    Mod { owner: &'w str, root: bool },
}

fn reach(world: &World, bits: u64) -> Reach<'_> {
    // An entity the call spawns is the mod's own.
    if bits & PROVISIONAL != 0 {
        return Reach::Free;
    }
    let Some(mut at) = Entity::try_from_bits(bits) else {
        return Reach::Free;
    };
    // (Bounded, so a cycle the host made can't hang the check.)
    for depth in 0..4096 {
        let Ok(entity) = world.get_entity(at) else {
            return Reach::Free;
        };
        if entity.contains::<HiddenFromMods>() {
            return Reach::Host;
        }
        if let Some(OwnedByMod(owner)) = entity.get::<OwnedByMod>() {
            return Reach::Mod {
                owner,
                root: depth == 0,
            };
        }
        match entity.get::<ChildOf>() {
            Some(parent) => at = parent.parent(),
            None => return Reach::Free,
        }
    }
    Reach::Host
}

/// What a command does to an entity, for [`refuse_out_of_reach`].
#[derive(Clone, Copy, PartialEq)]
enum Touch {
    /// Inserts on it (`ChildOf`: moves it).
    Insert {
        moves: bool,
    },
    Despawn,
    Observe,
    /// Puts an entity under it.
    Parent,
}

/// Refuses a call of `m`'s whose commands touch an entity out of its reach
/// (see [`HiddenFromMods`] and [`OwnedByMod`]). Checked against the world
/// before any command applies, so a refused call changes nothing.
pub(crate) fn refuse_out_of_reach(
    world: &World,
    m: &LoadedMod,
    calls: &[HostCall],
) -> Result<(), String> {
    let child_of = |component: u32| {
        m.command_components
            .get(component as usize)
            .is_some_and(|name| match m.component(name) {
                Ok(ComponentRef::Host { type_id, .. }) => {
                    *type_id == std::any::TypeId::of::<ChildOf>()
                }
                _ => false,
            })
    };
    for call in calls {
        let mut touches = Vec::new();
        match call {
            HostCall::Insert {
                entity,
                component,
                bytes,
                ..
            } => {
                let moves = child_of(*component);
                touches.push((*entity, Touch::Insert { moves }));
                if moves && let Some(parent) = bytes.get(..8) {
                    let parent = u64::from_le_bytes(parent.try_into().expect("8 bytes"));
                    touches.push((parent, Touch::Parent));
                }
            }
            HostCall::Despawn(entity) => touches.push((*entity, Touch::Despawn)),
            HostCall::Observe { entity, .. } => touches.push((*entity, Touch::Observe)),
            _ => {}
        }
        for (bits, touch) in touches {
            let allowed = match reach(world, bits) {
                Reach::Free => true,
                Reach::Host => false,
                Reach::Mod { owner, root } => {
                    owner == m.path
                        && !(root
                            && matches!(touch, Touch::Despawn | Touch::Insert { moves: true }))
                }
            };
            if !allowed {
                let what = match touch {
                    Touch::Insert { moves: true } => "move",
                    Touch::Insert { moves: false } => "change",
                    Touch::Despawn => "despawn",
                    Touch::Observe => "observe",
                    Touch::Parent => "put an entity under",
                };
                let whose = match reach(world, bits) {
                    Reach::Mod { owner, .. } if owner != m.path => {
                        format!("it's `{owner}`'s")
                    }
                    Reach::Mod { .. } => "the host keeps it in place for this mod".to_owned(),
                    _ => "it's the host's own".to_owned(),
                };
                let e = Entity::try_from_bits(bits)
                    .map_or_else(|| format!("{bits:#x}"), |e| format!("{e}"));
                return Err(format!(
                    "a command would {what} entity {e}, which is out of this mod's reach: {whose}"
                ));
            }
        }
    }
    Ok(())
}
