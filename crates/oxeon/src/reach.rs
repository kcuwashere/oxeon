//! Entities out of mods' reach: the host's own ([`HiddenFromMods`]) and
//! one mod's ([`OwnedByMod`]), as the editor keeps its frame and each
//! plugin's panel (docs/editor/API.md, "UI"). Checking costs a walk up
//! the hierarchy per command on an entity that existed before the call.
//!
//! Queries: every entity at or under an [`OwnedByMod`] one carries
//! [`Owned`] and its owner's marker, a zero-sized component registered per
//! mod name ([`marker`]). Each mod's queries take `Without<Owned>` or
//! `With<its marker>` (`systems.rs`), so they skip other mods' entities by
//! archetype, at no cost per row. The markers follow the hierarchy: a
//! mod's command putting an entity under another marks it (and what's
//! under it) before the insert, so no observer sees it unmarked
//! ([`premark`]); anything else that moves an entity, or adds or removes
//! an [`OwnedByMod`], is marked by a command at the next flush
//! ([`owner_inserted`], [`follow_moves`]).

use std::borrow::Cow;
use std::collections::HashMap;

use bevy_ecs::component::{ComponentCloneBehavior, ComponentDescriptor, ComponentId, StorageType};
use bevy_ecs::event::EntityEvent;
use bevy_ecs::hierarchy::{ChildOf, Children};
use bevy_ecs::lifecycle::{HookContext, Insert, Remove};
use bevy_ecs::prelude::*;
use bevy_ecs::ptr::OwningPtr;
use bevy_ecs::world::DeferredWorld;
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
/// Other mods can do none of these, to it or to anything under it, and
/// their queries skip it and everything under it (see [`Owned`]).
#[derive(Component, Clone, Debug, PartialEq, Eq)]
#[component(on_insert = owner_inserted, on_remove = owner_removed)]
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

/// Whether the component with index `component` in `m`'s command list is
/// Bevy's `ChildOf`.
pub(crate) fn is_child_of(m: &LoadedMod, component: u32) -> bool {
    m.command_components
        .get(component as usize)
        .is_some_and(|name| match m.component(name) {
            Ok(ComponentRef::Host { type_id, .. }) => *type_id == std::any::TypeId::of::<ChildOf>(),
            _ => false,
        })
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
    let child_of = |component: u32| is_child_of(m, component);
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

/// On every entity at or under an [`OwnedByMod`] one (itself included):
/// its owner's marker ([`marker`]), which the entity carries too. Mods'
/// queries skip an `Owned` entity unless it carries their own marker.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Owned(ComponentId);

/// Each owner's marker component, by mod name.
#[derive(Resource, Default)]
pub(crate) struct OwnerMarkers {
    markers: HashMap<String, ComponentId>,
    /// Whether [`follow_moves`]' observers are in.
    following: bool,
}

/// The marker of `owner`'s entities: a zero-sized component no mod can name
/// (it isn't in any mod's bindings), registered the first time it's asked
/// for.
pub(crate) fn marker(world: &mut World, owner: &str) -> ComponentId {
    if let Some(id) = world
        .get_resource::<OwnerMarkers>()
        .and_then(|m| m.markers.get(owner))
    {
        return *id;
    }
    // SAFETY: zero-sized and without drop: no value to manage; no
    // relationships.
    let descriptor = unsafe {
        ComponentDescriptor::new_with_layout(
            Cow::Owned(format!("oxeon::OwnedBy({owner})")),
            StorageType::Table,
            std::alloc::Layout::new::<()>(),
            None,
            false,
            false,
            ComponentCloneBehavior::Ignore,
            None,
        )
    };
    let id = world.register_component_with_descriptor(descriptor);
    world
        .get_resource_or_init::<OwnerMarkers>()
        .markers
        .insert(owner.to_owned(), id);
    id
}

/// The marker an entity under `parent` should carry.
fn under(world: &World, parent: Entity) -> Option<ComponentId> {
    world.get::<Owned>(parent).map(|o| o.0)
}

/// Gives `root` the marker `want` (none: unowned), then everything under it
/// what it should carry, stopping where it already does (below there it's
/// right already). An [`OwnedByMod`] entity keeps its own.
fn mark(world: &mut World, root: Entity, want: Option<ComponentId>) {
    let mut stack = vec![(root, want)];
    while let Some((e, want)) = stack.pop() {
        let Ok(entity) = world.get_entity(e) else {
            continue;
        };
        let want = match entity.get::<OwnedByMod>() {
            Some(OwnedByMod(owner)) => {
                let owner = owner.clone();
                Some(marker(world, &owner))
            }
            None => want,
        };
        let has = world.get::<Owned>(e).map(|o| o.0);
        if has == want {
            continue;
        }
        let mut entity = world.entity_mut(e);
        if let Some(old) = has {
            entity.remove::<Owned>().remove_by_id(old);
        }
        if let Some(new) = want {
            entity.insert(Owned(new));
            let ptr = std::ptr::NonNull::<()>::dangling().cast::<u8>();
            // SAFETY: `new` is a zero-sized component (`marker`): an aligned
            // pointer is a valid value.
            unsafe {
                entity.insert_by_id(new, OwningPtr::new(ptr));
            }
        }
        if let Some(children) = world.get::<Children>(e) {
            stack.extend(children.iter().map(|c| (c, want)));
        }
    }
}

/// Marks `e` and everything under it as they'll be once `e` is under
/// `parent`: called before a mod's command puts it there, so the insert's
/// observers (other mods' among them) never see it unmarked.
pub(crate) fn premark(world: &mut World, e: Entity, parent: Entity) {
    let want = under(world, parent);
    if want.is_some() || world.get::<Owned>(e).is_some() {
        mark(world, e, want);
    }
}

/// Marks `e` and what's under it by where it is now.
fn remark(world: &mut World, e: Entity) {
    let Some(parent) = world.get::<ChildOf>(e).map(ChildOf::parent) else {
        mark(world, e, None);
        return;
    };
    let want = under(world, parent);
    mark(world, e, want);
}

/// Marks an [`OwnedByMod`] entity and what's under it at the next flush,
/// and from the first one on, keeps the markers following the hierarchy
/// ([`follow_moves`]).
fn owner_inserted(mut world: DeferredWorld, context: HookContext) {
    let e = context.entity;
    world.commands().queue(move |world: &mut World| {
        follow_moves(world);
        remark(world, e);
    });
}

/// Unmarks an entity that's no longer [`OwnedByMod`] (marked as under its
/// parent), at the next flush.
fn owner_removed(mut world: DeferredWorld, context: HookContext) {
    let e = context.entity;
    world.commands().queue(move |world: &mut World| {
        if world
            .get_entity(e)
            .is_ok_and(|e| !e.contains::<OwnedByMod>())
        {
            remark(world, e);
        }
    });
}

/// Registers what queries need: known before any mod's system is built.
/// Adds no entity (observers and resources are), so a game without owned
/// entities keeps its world as it was.
pub(crate) fn register(world: &mut World) {
    world.register_component::<Owned>();
}

/// From the first [`OwnedByMod`] on: an entity moved (or orphaned) while it
/// or its new parent is owned is marked again at the next flush. Unowned
/// entities moving among unowned ones cost a lookup of two components.
/// (Before any entity is owned, no move changes a marker.)
fn follow_moves(world: &mut World) {
    let mut markers = world.get_resource_or_init::<OwnerMarkers>();
    if markers.following {
        return;
    }
    markers.following = true;
    world.add_observer(
        |event: On<Insert<ChildOf>>,
         owned: Query<(), With<Owned>>,
         parents: Query<&ChildOf>,
         mut commands: Commands| {
            let e = event.event().event_target();
            let parent_owned = parents.get(e).is_ok_and(|p| owned.contains(p.parent()));
            if owned.contains(e) || parent_owned {
                commands.queue(move |world: &mut World| remark(world, e));
            }
        },
    );
    world.add_observer(
        |event: On<Remove<ChildOf>>, owned: Query<(), With<Owned>>, mut commands: Commands| {
            let e = event.event().event_target();
            if owned.contains(e) {
                commands.queue(move |world: &mut World| remark(world, e));
            }
        },
    );
}
