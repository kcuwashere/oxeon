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
use std::collections::{HashMap, HashSet};

use bevy_ecs::component::{ComponentCloneBehavior, ComponentDescriptor, ComponentId, StorageType};
use bevy_ecs::event::EntityEvent;
use bevy_ecs::hierarchy::{ChildOf, Children};
use bevy_ecs::lifecycle::{HookContext, Insert, Remove};
use bevy_ecs::prelude::*;
use bevy_ecs::ptr::OwningPtr;
use bevy_ecs::world::DeferredWorld;
use bevy_reflect::TypeRegistry;
use oxeon_compiler::layout::{FieldView, View};
use oxeon_runtime::{HostCall, PROVISIONAL};

use crate::bridge::LoadedMod;
use crate::components::ComponentRef;
use crate::heap::Memory;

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

/// The type paths of Bevy's own components, beyond `bevy_ecs`'s, whose
/// entities no mod reaches (the plugin doesn't depend on their crates:
/// found in the type registry, when the game has them).
const ENGINE_TYPES: &[&str] = &[
    "bevy_window::window::Window",
    "bevy_window::monitor::Monitor",
    // The mouse's and touches' pointers: despawning one ends picking (UI
    // clicks).
    "bevy_picking::pointer::PointerId",
    "bevy_input::gamepad::Gamepad",
];

/// The components that mark Bevy's own entities: a resource's (Bevy keeps
/// resources on entities), an observer's (the game's, or a mod's), a
/// registered system's, a window, a monitor, a pointer or a gamepad. A mod's queries skip
/// them, and its commands on one do nothing, as on a despawned entity
/// ([`is_engine`]), even when it names one by its bits
/// (`Entity::from_bits`): despawning a resource's entity, or a window,
/// would end the game, and another's observer isn't the mod's.
///
/// `registry` is the one the caller already holds (reading
/// `AppTypeRegistry` again could wait on a writer behind its own lock).
pub(crate) fn engine_components(world: &World, registry: &TypeRegistry) -> Vec<ComponentId> {
    let components = world.components();
    let mut ids = vec![bevy_ecs::resource::IS_RESOURCE];
    ids.extend(components.component_id::<bevy_ecs::observer::Observer>());
    ids.extend(components.component_id::<bevy_ecs::system::SystemIdMarker>());
    ids.extend(
        ENGINE_TYPES
            .iter()
            .filter_map(|path| registry.get_with_type_path(path))
            .filter_map(|r| components.get_id(r.type_id())),
    );
    ids
}

/// [`engine_components`], each registered first: a mod's queries are
/// planned once, when it loads, so one registered later (the first
/// observer, or a monitor once a window opens) would otherwise be missing
/// from their filters. (Those the registry doesn't have aren't in this
/// game at all.)
pub(crate) fn register_engine_components(
    world: &mut World,
    registry: &TypeRegistry,
) -> Vec<ComponentId> {
    world.register_component::<bevy_ecs::observer::Observer>();
    world.register_component::<bevy_ecs::system::SystemIdMarker>();
    for path in ENGINE_TYPES {
        if let Some(reflect) = registry
            .get_with_type_path(path)
            .and_then(|r| r.data::<ReflectComponent>())
        {
            reflect.register_component(world);
        }
    }
    engine_components(world, registry)
}

/// Whether `entity` is one of Bevy's own (see [`engine_components`],
/// which gives `engine`).
pub(crate) fn is_engine(world: &World, entity: Entity, engine: &[ComponentId]) -> bool {
    world
        .get_entity(entity)
        .is_ok_and(|e| engine.iter().any(|id| e.contains_id(*id)))
}

/// Whose an entity is, by its nearest marked ancestor (itself included).
enum Reach<'w> {
    /// Nobody's: every mod's, as the game's world is.
    Free,
    /// Bevy's own ([`engine_components`]): commands on it do nothing, as
    /// on a despawned entity; naming it is refused.
    Engine,
    /// The host's ([`HiddenFromMods`]).
    Host,
    /// A mod's: the [`OwnedByMod`] entity itself (`root`) or under it.
    Mod { owner: &'w str, root: bool },
}

fn reach<'w>(world: &'w World, engine: &[ComponentId], bits: u64) -> Reach<'w> {
    // An entity the call spawns is the mod's own.
    if bits & PROVISIONAL != 0 {
        return Reach::Free;
    }
    let Some(mut at) = Entity::try_from_bits(bits) else {
        return Reach::Free;
    };
    if is_engine(world, at, engine) {
        return Reach::Engine;
    }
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

/// Whether the component with index `component` in `m`'s command list is
/// Bevy's `Children`.
fn is_children(m: &LoadedMod, component: u32) -> bool {
    m.command_components
        .get(component as usize)
        .is_some_and(|name| match m.component(name) {
            Ok(ComponentRef::Host { type_id, .. }) => {
                *type_id == std::any::TypeId::of::<Children>()
            }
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
    /// Inserts `Children` on it: its children would leave it, unmarked.
    Strip,
    Despawn,
    Observe,
    /// Puts an entity under it.
    Parent,
    /// Names it in a value: a component's, an event's or a message's field.
    Name,
}

/// The `Entity` values in `value`: its structs' and enum variants' fields
/// (an `Option<Entity>` too), and the elements of its `Vec`s, read
/// through `mem` (a relationship target's `Vec<Entity>`, which Bevy
/// despawns with its entity).
fn entities_in(value: View<'_, '_>, out: &mut Vec<u64>, mem: &mut dyn Memory) {
    let fields: Vec<_> = match value.variant_fields() {
        Some((_, fields)) => fields.collect(),
        None => value.fields().collect(),
    };
    for (f, view) in fields {
        field_entities(view, f.type_name() == "Entity", out, mem);
    }
}

/// The `Entity` values in a field's `view` (one of type `Entity` itself
/// when `entity`).
fn field_entities(view: FieldView<'_, '_>, entity: bool, out: &mut Vec<u64>, mem: &mut dyn Memory) {
    match view {
        FieldView::Struct(inner) | FieldView::Enum(inner) if entity => {
            if let Some(bits) = inner.bytes().get(..8) {
                out.push(u64::from_le_bytes(bits.try_into().expect("8 bytes")));
            }
        }
        FieldView::Struct(inner) | FieldView::Enum(inner) => entities_in(inner, out, mem),
        FieldView::Vec(parts, elem) => {
            let stride = elem.size();
            let len = parts.len as usize;
            // Read as when the call returned (`Snapshot`). One that wasn't
            // read then can't be built when it applies either (the same
            // read fails), so what it names never reaches Bevy; and a mod's
            // own types go in as bytes no Bevy code reads.
            let Some(n) = len.checked_mul(stride).filter(|n| *n > 0) else {
                return;
            };
            let Ok(bytes) = mem.read(parts.ptr, n) else {
                return;
            };
            let entity = elem.type_name() == "Entity";
            for i in 0..len {
                if let Some(view) = elem.view(&bytes[i * stride..]) {
                    field_entities(view, entity, out, mem);
                }
            }
        }
        FieldView::Scalar(..) | FieldView::String(_) | FieldView::Handle(..) => {}
    }
}

/// The entities named in the value of `m`'s type with index `ty`.
fn named(m: &LoadedMod, ty: u32, bytes: &[u8], mem: &mut dyn Memory) -> Vec<u64> {
    let mut out = Vec::new();
    if let Some(name) = m.command_components.get(ty as usize)
        && let Ok(layout) = m.layout(name)
        && let Some(view) = layout.view(bytes)
    {
        entities_in(view, &mut out, mem);
    }
    out
}

/// Refuses a call of `m`'s whose commands touch an entity out of its reach
/// (see [`HiddenFromMods`] and [`OwnedByMod`]). Checked against the world
/// before any command applies, so a refused call changes nothing.
pub(crate) fn refuse_out_of_reach(
    world: &World,
    m: &LoadedMod,
    calls: &[HostCall],
    engine: &[ComponentId],
    mem: &mut dyn Memory,
) -> Result<(), String> {
    let child_of = |component: u32| is_child_of(m, component);
    let confined = world.contains_resource::<Confined>();
    // The parent each entity is given by the call (the last one).
    let mut moves: HashMap<u64, u64> = HashMap::new();
    // For `confined`: what the call spawns and despawns, in order, and an
    // entity it puts under one already despawned (Bevy then drops the
    // `ChildOf`, leaving it at the root).
    let mut spawned: Vec<u64> = Vec::new();
    let mut gone: HashSet<u64> = HashSet::new();
    let mut loose: Option<u64> = None;
    for call in calls {
        let mut touches = Vec::new();
        match call {
            HostCall::Spawn(entity) => spawned.push(*entity),
            HostCall::Insert {
                entity,
                component,
                bytes,
                ..
            } => {
                let moved = child_of(*component);
                if is_children(m, *component) {
                    touches.push((*entity, Touch::Strip));
                } else {
                    touches.push((*entity, Touch::Insert { moves: moved }));
                }
                if moved {
                    if let Some(parent) = bytes.get(..8) {
                        let parent = u64::from_le_bytes(parent.try_into().expect("8 bytes"));
                        touches.push((parent, Touch::Parent));
                        moves.insert(*entity, parent);
                        if gone.contains(&parent) && !gone.contains(entity) {
                            loose.get_or_insert(*entity);
                        }
                    }
                } else {
                    touches.extend(
                        named(m, *component, bytes, mem)
                            .into_iter()
                            .map(|e| (e, Touch::Name)),
                    );
                }
            }
            HostCall::Write { ty, bytes } | HostCall::Trigger { ty, bytes } => {
                touches.extend(
                    named(m, *ty, bytes, mem)
                        .into_iter()
                        .map(|e| (e, Touch::Name)),
                );
            }
            HostCall::Despawn(entity) => {
                gone.insert(*entity);
                touches.push((*entity, Touch::Despawn));
            }
            HostCall::Observe { entity, .. } => touches.push((*entity, Touch::Observe)),
            _ => {}
        }
        for (bits, touch) in touches {
            let allowed = match reach(world, engine, bits) {
                // Confined, a mod's entities are all under its own nodes:
                // one of nobody's that existed before the call isn't its.
                Reach::Free => {
                    !confined
                        || bits & PROVISIONAL != 0
                        || matches!(touch, Touch::Parent | Touch::Name)
                }
                // Skipped when applied, as a despawned entity is (so a
                // mod can't tell Bevy's entities from gone ones by what
                // its commands on them do); one in a value, or a parent,
                // would reach the game's code or Bevy's.
                Reach::Engine => !matches!(touch, Touch::Parent | Touch::Name),
                Reach::Host => false,
                Reach::Mod { owner, root } => {
                    owner == m.path
                        && touch != Touch::Strip
                        && !(root
                            && matches!(touch, Touch::Despawn | Touch::Insert { moves: true }))
                }
            };
            if !allowed {
                let what = match touch {
                    Touch::Insert { moves: true } => "move",
                    Touch::Insert { moves: false } => "change",
                    Touch::Strip => "empty the children of",
                    Touch::Despawn => "despawn",
                    Touch::Observe => "observe",
                    Touch::Parent => "put an entity under",
                    Touch::Name => "name",
                };
                let whose = match reach(world, engine, bits) {
                    Reach::Engine => {
                        "it's Bevy's own (a resource's, an observer's, a window)".to_owned()
                    }
                    Reach::Mod { owner, .. } if owner != m.path => {
                        format!("it's `{owner}`'s")
                    }
                    Reach::Mod { .. } if touch == Touch::Strip => {
                        "its children would leave this mod's nodes".to_owned()
                    }
                    Reach::Mod { .. } => "the host keeps it in place for this mod".to_owned(),
                    Reach::Free => "it isn't under this mod's own nodes".to_owned(),
                    _ => "it's the host's own".to_owned(),
                };
                return Err(format!(
                    "a command would {what} entity {}, which is out of this mod's reach: {whose}",
                    show(bits)
                ));
            }
        }
    }
    if confined {
        let outside = loose.or_else(|| {
            spawned
                .iter()
                .chain(moves.keys())
                .copied()
                .find(|e| !gone.contains(e) && !under_own(world, m, &moves, &gone, *e))
        });
        if let Some(e) = outside {
            return Err(format!(
                "a command would leave entity {} outside this mod's own nodes: the host keeps a mod's entities under the nodes it gives it (its panels)",
                show(e)
            ));
        }
    }
    refuse_hiding(world, m, &moves, engine)
}

/// Set by [`OwnedByMod::confine`].
#[derive(Resource)]
pub(crate) struct Confined;

/// Whether `e` ends the call at or under an [`OwnedByMod`] of `m`'s own,
/// its parents taken from the call's `moves`, then from the world; an
/// ancestor the call despawns takes `e` with it (`loose` caught a
/// `ChildOf` given after the despawn). A cycle, or a parent that isn't
/// there, is outside.
fn under_own(
    world: &World,
    m: &LoadedMod,
    moves: &HashMap<u64, u64>,
    gone: &HashSet<u64>,
    e: u64,
) -> bool {
    let mut at = e;
    for _ in 0..4096 {
        if at != e && gone.contains(&at) {
            return true;
        }
        let mut world_parent = None;
        if at & PROVISIONAL == 0 {
            let Some(entity) = Entity::try_from_bits(at).and_then(|a| world.get_entity(a).ok())
            else {
                return false;
            };
            // (The host places an `OwnedByMod` entity: a mod can't move it.)
            if let Some(OwnedByMod(owner)) = entity.get::<OwnedByMod>() {
                return *owner == m.path;
            }
            world_parent = entity.get::<ChildOf>().map(|c| c.parent().to_bits());
        }
        match moves.get(&at).copied().or(world_parent) {
            Some(parent) => at = parent,
            None => return false,
        }
    }
    false
}

fn show(bits: u64) -> String {
    Entity::try_from_bits(bits).map_or_else(|| format!("{bits:#x}"), |e| format!("{e}"))
}

/// Refuses moves that would bring an entity `m` didn't spawn under its own
/// nodes (where other mods' queries no longer see it), with what's under
/// it, as the hierarchy will be once the call's `moves` apply.
fn refuse_hiding(
    world: &World,
    m: &LoadedMod,
    moves: &HashMap<u64, u64>,
    engine: &[ComponentId],
) -> Result<(), String> {
    if moves.is_empty() {
        return Ok(());
    }
    let parent = |bits: u64| -> Option<u64> {
        if let Some(p) = moves.get(&bits) {
            return Some(*p);
        }
        let e = Entity::try_from_bits(bits).filter(|_| bits & PROVISIONAL == 0)?;
        world.get::<ChildOf>(e).map(|c| c.parent().to_bits())
    };
    let own_now = |bits: u64| matches!(reach(world, engine, bits), Reach::Mod { owner, .. } if owner == m.path);
    // Whether `bits` ends up at or under one of `m`'s own nodes.
    let ends_own = |mut at: u64| {
        for _ in 0..4096 {
            if at & PROVISIONAL == 0
                && let Some(e) = Entity::try_from_bits(at)
                && let Ok(entity) = world.get_entity(e)
            {
                if entity.contains::<HiddenFromMods>() {
                    return false;
                }
                if let Some(OwnedByMod(owner)) = entity.get::<OwnedByMod>() {
                    return *owner == m.path;
                }
            }
            match parent(at) {
                Some(p) => at = p,
                None => return false,
            }
        }
        false
    };
    let spawned = world
        .get_resource::<crate::ModSpawns>()
        .and_then(|s| s.0.get(&m.path));
    let mine = |bits: u64| {
        bits & PROVISIONAL != 0
            || own_now(bits)
            || Entity::try_from_bits(bits)
                .is_some_and(|e| spawned.is_some_and(|list| list.contains(&e)))
    };
    for &moved in moves.keys() {
        if own_now(moved) || !ends_own(moved) {
            continue;
        }
        // It and what will be under it (moves within the call elsewhere
        // checked on their own; below an entity already in the mod's nodes,
        // everything is).
        let mut stack = vec![moved];
        let mut seen = 0usize;
        while let Some(at) = stack.pop() {
            seen += 1;
            if seen > 1 << 16 {
                return Err("a command would move too large a hierarchy".to_owned());
            }
            if own_now(at) && at != moved {
                continue;
            }
            if !mine(at) {
                return Err(format!(
                    "a command would put entity {} under this mod's own nodes, which is out of this mod's reach: this mod didn't spawn it",
                    show(at)
                ));
            }
            if at & PROVISIONAL == 0
                && let Some(children) =
                    Entity::try_from_bits(at).and_then(|e| world.get::<Children>(e))
            {
                stack.extend(
                    children
                        .iter()
                        .map(Entity::to_bits)
                        .filter(|c| !moves.contains_key(c)),
                );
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

impl OwnedByMod {
    /// Makes the queries of mods loaded from now on skip other mods' owned
    /// entities. Without it, a mod's queries get that filter only if an
    /// `OwnedByMod` entity existed when its systems were built; so a host
    /// that marks entities once mods run (the editor, opening their panels)
    /// calls this first. A game that never does keeps its world as it was:
    /// no resource, component or observer of this.
    pub fn isolate_queries(world: &mut World) {
        world.register_component::<Owned>();
        follow_moves(world);
    }

    /// Keeps every mod's entities under the `OwnedByMod` entities the host
    /// gives it, from now on: a mod's call whose commands would leave an
    /// entity it spawns or moves anywhere else (at the root, under an
    /// entity of nobody's, or under one gone), or would insert on, despawn
    /// or observe an entity of nobody's that existed before the call, is
    /// refused before any of them applies (a failure, as
    /// [`crate::ModReport::Failed`] reports). For a host whose mods draw
    /// only in the nodes it gives them, as the editor's plugins in their
    /// panels: a root node of a mod's would be laid out over the host's.
    /// A game that never calls it is unchanged.
    pub fn confine(world: &mut World) {
        world.insert_resource(Confined);
    }
}

/// The filter a query of `owner`'s takes (`Without<Owned>` or `With<its
/// marker>`), once owned entities are in play ([`OwnerMarkers`] exists);
/// before that, none, and nothing is added to the world.
pub(crate) fn query_filter(world: &mut World, owner: &str) -> Option<(ComponentId, ComponentId)> {
    world.get_resource::<OwnerMarkers>()?;
    let owned = world.register_component::<Owned>();
    Some((owned, marker(world, owner)))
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
