//! The game's events for mods' observers (`app.add_observer(on_hit)` with
//! `fn on_hit(hit: On<Hit>, ..)`): the host calls back into the mod when
//! the game triggers one, as Bevy calls a Rust observer.
//!
//! Bevy keeps observers per event type, which only a typed function can
//! name, so exposing an event type captures one ([`EventFns`]). Events a
//! mod declares itself are all one Rust type, [`ModEvent`], told apart by
//! name and layout as mods' own messages are.

use std::any::TypeId;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use bevy_ecs::prelude::*;
use bevy_reflect::{FromReflect, PartialReflect, Reflect};
use oxeon_compiler::{SystemInfo, SystemParam};

use crate::bindings::OxeonBindings;
use crate::bridge::LoadedMod;
use crate::messages::ModMessages;

/// Typed access to the game's events of one type.
#[derive(Clone, Copy)]
pub(crate) struct EventFns {
    /// A mod's observer of this event type, to spawn, with what it
    /// captures (a closure's; empty for a function).
    pub observe: fn(
        &mut World,
        &OxeonBindings,
        &Arc<LoadedMod>,
        &SystemInfo,
        Option<crate::captures::Kept>,
    ) -> Observer,
    /// Whether the event is about an entity (Bevy's `EntityEvent`), so an
    /// observer of one entity runs for it.
    pub about_entity: bool,
    /// Whether `trigger` would work: the value makes an event.
    pub check: fn(&dyn PartialReflect) -> bool,
    /// Triggers an event built from a reflected value (a mod's
    /// `commands.trigger(..)`); false if it doesn't convert.
    pub trigger: fn(&mut World, &dyn PartialReflect) -> bool,
    /// Whether mods may trigger it: not an event only the host triggers
    /// ([`crate::OxeonAppExt::expose_host_event_to_mods`]).
    pub mods_trigger: bool,
}

impl EventFns {
    pub fn of<E>() -> Self
    where
        E: for<'a> Event<Trigger<'a>: Default> + Reflect + FromReflect,
    {
        EventFns {
            observe: crate::systems::observer::<E>,
            about_entity: about_entity::<E>(),
            check: |value| E::from_reflect(value).is_some(),
            trigger: |world, value| match E::from_reflect(value) {
                Some(event) => {
                    world.trigger(event);
                    true
                }
                None => false,
            },
            mods_trigger: true,
        }
    }
}

/// Whether `E` is about an entity: its trigger is Bevy's for an
/// `EntityEvent` (`#[derive(EntityEvent)]`, propagating or not), which
/// runs the observers of its target. Bevy's trait isn't there to ask of a
/// type known only as an `Event`, so its trigger type tells.
fn about_entity<E: Event>() -> bool {
    std::any::type_name::<E::Trigger<'static>>()
        .split('<')
        .next()
        .is_some_and(|t| {
            t == std::any::type_name::<bevy_ecs::event::EntityTrigger>()
                || t.ends_with("::PropagateEntityTrigger")
        })
}

/// An event a mod declared itself (`#[derive(Event)] struct Ping { .. }`),
/// as it crosses: the mod's value, keyed as mods' own messages are
/// ([`crate::messages::ModMessages::key`]), so every mod that declares the
/// same event, laid out the same, observes it. What one owning memory
/// owns counts against its trigger's room until its observers ran (the
/// event is dropped then).
#[derive(Event)]
pub(crate) struct ModEvent {
    pub key: String,
    pub value: crate::messages::Sent,
}

/// How deep mods' triggers may nest: an observer triggering an event
/// whose observer triggers one, and so on. One that triggers what it
/// observes would never end (Rust's overflows the stack). Lifecycle
/// observers nest too: each call's commands apply one level deeper
/// (`systems::apply`), so `On<Add<T>>` spawning a `T` stops here as well.
pub(crate) const MAX_TRIGGER_DEPTH: u32 = 64;

/// How many events mods may trigger in a frame, all together: an
/// observer triggering two events for each it observes would double
/// them at each level, within [`MAX_TRIGGER_DEPTH`].
pub(crate) const MAX_TRIGGERS_PER_FRAME: u32 = 10_000;

/// Where mods' triggers are: how deep the one running now is nested,
/// and how many there were this frame.
#[derive(Resource, Default)]
pub(crate) struct ModTriggers {
    /// 0 outside mods' commands; 1 inside the observers of what one
    /// call's commands set off (an event it triggered, a component it
    /// inserted); ..
    pub depth: u32,
    count: AtomicU32,
}

impl ModTriggers {
    /// Starts a frame's count.
    pub fn new_frame(&mut self) {
        *self.count.get_mut() = 0;
    }

    /// Takes `n` triggers out of the frame's; why not, past the limits.
    /// `depth` is where the call that triggers them ran.
    pub fn take(&self, n: u32, depth: u32) -> Result<(), String> {
        if n == 0 {
            return Ok(());
        }
        if depth >= MAX_TRIGGER_DEPTH {
            return Err(format!(
                "triggers an event from observers nested {MAX_TRIGGER_DEPTH} deep: an observer that triggers what it observes never ends"
            ));
        }
        let before = self.count.fetch_add(n, Ordering::Relaxed);
        if before.saturating_add(n) > MAX_TRIGGERS_PER_FRAME {
            return Err(format!(
                "triggers more than {MAX_TRIGGERS_PER_FRAME} events in a frame, with the other mods' triggers"
            ));
        }
        Ok(())
    }
}

/// The typed functions for each event type the game exposed.
#[derive(Resource, Default)]
pub(crate) struct EventFnsMap(pub HashMap<TypeId, EventFns>);

/// Bevy's lifecycle events, which a mod observes as Rust does
/// (`On<Add<Health>>`): for any component, the game's or the mod's,
/// without the game exposing the event.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Lifecycle {
    Add,
    Insert,
    Discard,
    Remove,
    Despawn,
}

/// The lifecycle event `ty` names (`Add<Health>`), and its components
/// (a tuple's: `Add<(A, B)>` runs for either).
pub(crate) fn lifecycle(ty: &str) -> Option<(Lifecycle, Vec<&str>)> {
    let (kind, rest) = ty.split_once('<')?;
    let kind = match kind {
        "Add" => Lifecycle::Add,
        "Insert" => Lifecycle::Insert,
        "Discard" => Lifecycle::Discard,
        "Remove" => Lifecycle::Remove,
        "Despawn" => Lifecycle::Despawn,
        _ => return None,
    };
    let inner = rest.strip_suffix('>')?.trim();
    let components = match inner.strip_prefix('(').and_then(|t| t.strip_suffix(')')) {
        Some(tuple) => split_top(tuple),
        None => vec![inner],
    };
    Some((kind, components))
}

/// `list` split at its top-level commas (`A, B<C, D>` is two).
fn split_top(list: &str) -> Vec<&str> {
    let (mut out, mut depth, mut start) = (Vec::new(), 0usize, 0);
    for (i, c) in list.char_indices() {
        match c {
            '<' | '(' | '[' => depth += 1,
            '>' | ')' | ']' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                out.push(list[start..i].trim());
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(list[start..].trim());
    out.retain(|c| !c.is_empty());
    out
}

/// What a mod's observer observes, worked out when the mod loads: how
/// to make it, again for each entity it observes.
#[derive(Clone)]
pub(crate) enum Observes {
    /// One of the game's events.
    Game(EventFns),
    /// One of Bevy's lifecycle events, on these components.
    Lifecycle(Lifecycle, Vec<bevy_ecs::component::ComponentId>),
    /// A mod's own event, with this key ([`ModMessages::key`]).
    Own(String),
}

impl Observes {
    /// What the mod's observer `info` observes, from its `On<E>`; why it
    /// can't be one.
    pub fn of(
        world: &mut World,
        bindings: &OxeonBindings,
        m: &LoadedMod,
        info: &SystemInfo,
    ) -> Result<Observes, String> {
        let Some(SystemParam::On {
            ty,
            lifecycle: is_lifecycle,
        }) = on_param(info)
        else {
            return Err(format!(
                "an observer takes `On<E>` as its first parameter (`fn {}(event: On<E>, ..)`)",
                info.name
            ));
        };
        // Bevy's own lifecycle events, as the compiler found them: a type
        // of the mod's or the game's named `Add<..>` is an event of its own.
        if *is_lifecycle {
            let (kind, names) = lifecycle(ty)
                .ok_or_else(|| format!("`{ty}` isn't one of Bevy's lifecycle events"))?;
            // With no component, Bevy would run the observer for every
            // component added to (or removed from) any entity, the game's
            // that mods don't see too.
            if names.is_empty() {
                return Err(format!(
                    "`{ty}` names no component: an observer of a lifecycle event names the components it's about (`On<{kind:?}<Health>>`)"
                ));
            }
            let registry = world.resource::<AppTypeRegistry>().clone();
            let registry = registry.read();
            let mut ids = Vec::new();
            for name in names {
                let (_, id) = crate::systems::registered(world, &registry, bindings, m, name)?;
                ids.push(id);
            }
            return Ok(Observes::Lifecycle(kind, ids));
        }
        let fns = bindings
            .events
            .get(ty)
            .and_then(|id| world.get_resource::<EventFnsMap>()?.0.get(id).copied())
            .ok_or_else(|| {
                format!("`{ty}` isn't an event type the game gives mods (`expose_event_to_mods`)")
            });
        match fns {
            Ok(fns) => Ok(Observes::Game(fns)),
            // The mod's own event: not one of the game's types.
            Err(e)
                if !bindings.components.contains_key(ty) && !bindings.messages.contains_key(ty) =>
            {
                let layout = m.layout(ty).map_err(|_| e)?;
                Ok(Observes::Own(ModMessages::key(ty, layout)))
            }
            Err(e) => Err(e),
        }
    }

    /// Whether its events are about an entity, so an observer of one
    /// entity runs for them (Rust's `observe` takes an `EntityEvent`).
    pub fn about_entity(&self) -> bool {
        match self {
            Observes::Game(fns) => fns.about_entity,
            Observes::Lifecycle(..) => true,
            // `ModEvent` is a plain `Event`: no target.
            Observes::Own(_) => false,
        }
    }

    /// The mod's observer `info` of it, to spawn, with what it captures
    /// (a closure's, kept by the observer for its calls; `None` for a
    /// function).
    pub fn observer(
        &self,
        world: &mut World,
        bindings: &OxeonBindings,
        m: &Arc<LoadedMod>,
        info: &SystemInfo,
        captures: Option<crate::captures::Kept>,
    ) -> Observer {
        use crate::systems::lifecycle_observer as o;
        let c = captures;
        match self {
            Observes::Game(fns) => (fns.observe)(world, bindings, m, info, c),
            Observes::Lifecycle(kind, components) => match kind {
                Lifecycle::Add => o::<Add<()>>(world, bindings, m, info, c),
                Lifecycle::Insert => o::<Insert<()>>(world, bindings, m, info, c),
                Lifecycle::Discard => o::<Discard<()>>(world, bindings, m, info, c),
                Lifecycle::Remove => o::<Remove<()>>(world, bindings, m, info, c),
                Lifecycle::Despawn => o::<Despawn<()>>(world, bindings, m, info, c),
            }
            .with_components(components.iter().copied()),
            Observes::Own(key) => {
                crate::systems::own_observer(world, bindings, m, info, key.clone(), c)
            }
        }
    }
}

/// An observer's `On<E>`: its first parameter, after a closure's
/// captures.
pub(crate) fn on_param(info: &SystemInfo) -> Option<&SystemParam> {
    match info.params.first() {
        Some(SystemParam::Captures { .. }) => info.params.get(1),
        first => first,
    }
}

/// How many observers of entities a mod may have at once, all together:
/// they're kept (a Bevy `Observer` entity each, its system built from the
/// mod's) until their entity despawns, so this bounds what a mod's
/// observers hold, as 10,000 entities each observed once (every enemy of
/// a large game) still fit.
pub(crate) const MAX_ENTITY_OBSERVERS: usize = 10_000;

/// How many observers a mod may have on one entity. Observing an entity
/// twice adds two observers, as in Bevy, and an event about it runs each:
/// a system that observes the same entity each frame (a bug, in Rust
/// too) would make each event cost more each frame. 64 is many more
/// than a mod observing an entity for each event it cares about needs,
/// and bounds one event's calls of a mod's observers to 64 per entity it
/// reaches (one per entity up the `ChildOf`s for a propagating event);
/// a mod observing each frame fails within about a second, where the
/// bug is plain to see.
pub(crate) const MAX_OBSERVERS_PER_ENTITY: u32 = 64;

/// How many bytes closures observing entities may capture, all of a
/// mod's together: the host keeps each observer's copy until its entity
/// despawns, so this bounds what they hold, as [`MAX_ENTITY_OBSERVERS`]
/// does their number. 1 MiB is 100 bytes for each of 10,000 observers
/// (an entity and a few numbers each), or a few large ones.
pub(crate) const MAX_CAPTURE_BYTES: usize = 1 << 20;

/// A mod's observers of entities, counted (those its calls' commands
/// will add among them, reserved when the call returned), all together,
/// by entity and by the bytes their closures capture: what
/// [`MAX_ENTITY_OBSERVERS`], [`MAX_OBSERVERS_PER_ENTITY`] and
/// [`MAX_CAPTURE_BYTES`] are checked against, with no world at hand. An
/// observer's count goes with its [`ObserverSlot`].
#[derive(Default, Debug)]
pub(crate) struct ObserverCounts {
    total: usize,
    /// By the entity's bits as the mod gave them (a reserved observer of
    /// an entity the call spawns: by the call's stand-in for it).
    by_entity: HashMap<u64, u32>,
    bytes: usize,
}

pub(crate) type SharedObserverCounts = Arc<std::sync::Mutex<ObserverCounts>>;

fn lock(counts: &SharedObserverCounts) -> std::sync::MutexGuard<'_, ObserverCounts> {
    counts.lock().unwrap_or_else(|e| e.into_inner())
}

/// One `observe`'s room: its entity (as [`ObserverCounts::by_entity`]
/// keys it) and the bytes its closure captures.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Room {
    pub key: u64,
    pub bytes: usize,
}

impl ObserverCounts {
    fn add(&mut self, room: Room, n: u32) {
        self.total += n as usize;
        *self.by_entity.entry(room.key).or_default() += n;
        self.bytes += room.bytes;
    }

    fn remove(&mut self, room: Room) {
        self.total = self.total.saturating_sub(1);
        self.bytes = self.bytes.saturating_sub(room.bytes);
        if let Some(n) = self.by_entity.get_mut(&room.key) {
            *n -= 1;
            if *n == 0 {
                self.by_entity.remove(&room.key);
            }
        }
    }
}

/// Reserves room for the observers a call's commands add (`rooms`, one
/// for each `observe`), or fails, reserving nothing, if they'd go past a
/// limit. [`take_reserved`] gives each back as its command applies.
pub(crate) fn reserve_observers(
    counts: &SharedObserverCounts,
    rooms: &[Room],
) -> Result<(), String> {
    if rooms.is_empty() {
        return Ok(());
    }
    let mut batch: HashMap<u64, u32> = HashMap::new();
    let mut bytes = 0usize;
    for r in rooms {
        *batch.entry(r.key).or_default() += 1;
        bytes = bytes.saturating_add(r.bytes);
    }
    let mut c = lock(counts);
    if c.total + rooms.len() > MAX_ENTITY_OBSERVERS {
        return Err(format!(
            "observes entities with more than {MAX_ENTITY_OBSERVERS} observers of entities at once"
        ));
    }
    for (e, n) in &batch {
        if c.by_entity.get(e).copied().unwrap_or(0) + n > MAX_OBSERVERS_PER_ENTITY {
            return Err(format!(
                "observes an entity with more than {MAX_OBSERVERS_PER_ENTITY} observers on one entity (each `observe` adds one, as in Bevy)"
            ));
        }
    }
    if c.bytes.saturating_add(bytes) > MAX_CAPTURE_BYTES {
        return Err(format!(
            "observes entities with more than {MAX_CAPTURE_BYTES} bytes of what closures observing entities capture, at once"
        ));
    }
    for r in rooms {
        c.add(*r, 1);
    }
    Ok(())
}

/// Takes `n` more bytes for what a closure observer captures (grown
/// since its `observe`), or fails, taking nothing, past
/// [`MAX_CAPTURE_BYTES`].
pub(crate) fn take_bytes(counts: &SharedObserverCounts, n: usize) -> Result<(), String> {
    let mut c = lock(counts);
    if c.bytes.saturating_add(n) > MAX_CAPTURE_BYTES {
        return Err(format!(
            "observes entities with more than {MAX_CAPTURE_BYTES} bytes of what closures observing entities capture, at once"
        ));
    }
    c.bytes += n;
    Ok(())
}

/// Counts `n` bytes that are held already, past the limit if need be:
/// a closure value waiting for its drop (`captures::PendingDrop`), whose
/// room was counted while its observer kept it.
pub(crate) fn hold_bytes(counts: &SharedObserverCounts, n: usize) {
    let mut c = lock(counts);
    c.bytes = c.bytes.saturating_add(n);
}

/// Gives back `n` bytes [`take_bytes`] or [`hold_bytes`] took.
pub(crate) fn give_bytes(counts: &SharedObserverCounts, n: usize) {
    let mut c = lock(counts);
    c.bytes = c.bytes.saturating_sub(n);
}

/// Gives back the room reserved for one `observe`, its observer not
/// spawned.
pub(crate) fn give_back(counts: &SharedObserverCounts, room: Room) {
    lock(counts).remove(room);
}

/// Moves the room reserved for one `observe` to its observer, about to
/// be spawned on `entity`: the [`ObserverSlot`] to spawn it with.
pub(crate) fn take_reserved(
    counts: &SharedObserverCounts,
    room: Room,
    entity: Entity,
) -> ObserverSlot {
    let mut c = lock(counts);
    c.remove(room);
    let room = Room {
        key: entity.to_bits(),
        bytes: room.bytes,
    };
    c.add(room, 1);
    ObserverSlot {
        counts: counts.clone(),
        room,
    }
}

/// On a mod's observer of an entity: its count (and its captures' bytes)
/// in the mod's [`ObserverCounts`], given back when the observer goes
/// (despawned with its entity, or when the mod unloads).
#[derive(Component)]
pub(crate) struct ObserverSlot {
    counts: SharedObserverCounts,
    room: Room,
}

impl Drop for ObserverSlot {
    fn drop(&mut self) {
        lock(&self.counts).remove(self.room);
    }
}

/// The room reserved for a call's `observe`s not applied yet (in order),
/// given back if the call's commands stop early.
pub(crate) struct Reserved {
    pub counts: SharedObserverCounts,
    pub rooms: std::collections::VecDeque<Room>,
}

impl Drop for Reserved {
    fn drop(&mut self) {
        let mut c = lock(&self.counts);
        for room in self.rooms.drain(..) {
            c.remove(room);
        }
    }
}

/// What each function the mod observes entities with
/// ([`crate::bridge::LoadedMod::observed`]) observes, or why it can't
/// observe an entity: worked out when the mod loads, so a call's
/// `observe` commands are checked before any applies.
pub(crate) fn entity_observers(
    world: &mut World,
    bindings: &OxeonBindings,
    m: &LoadedMod,
) -> Vec<Result<Observes, String>> {
    m.observed
        .iter()
        .map(|name| {
            let info = m
                .systems
                .iter()
                .find(|s| {
                    s.name == *name && s.schedule.as_deref() == Some(oxeon_compiler::ENTITY_OBSERVER)
                })
                .ok_or_else(|| format!("`{name}` isn't compiled as an observer"))?;
            let observes = Observes::of(world, bindings, m, info)?;
            if !observes.about_entity() {
                let Some(SystemParam::On { ty, .. }) = on_param(info) else {
                    unreachable!("`Observes::of` found its `On`");
                };
                return Err(format!(
                    "`{name}` observes an entity, but `{ty}` isn't about an entity: an observer of one entity takes one of the game's events about an entity (an `EntityEvent`) or a lifecycle event (`On<Add<Health>>`)"
                ));
            }
            Ok(observes)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lifecycle_events_by_name() {
        assert_eq!(
            lifecycle("Add<Health>"),
            Some((Lifecycle::Add, vec!["Health"]))
        );
        assert_eq!(
            lifecycle("Remove<(Health, Foo<A, B>)>"),
            Some((Lifecycle::Remove, vec!["Health", "Foo<A, B>"]))
        );
        assert_eq!(lifecycle("Add<()>"), Some((Lifecycle::Add, vec![])));
        assert_eq!(lifecycle("Damage"), None);
        assert_eq!(lifecycle("Hit<Health>"), None);
    }

    /// `about_entity` tells by the name of Bevy's trigger types: pinned
    /// here so a Bevy upgrade that renames or moves them fails loudly.
    #[test]
    fn events_about_an_entity_by_their_trigger() {
        #[derive(Event)]
        struct Plain;
        #[derive(EntityEvent)]
        struct OfOne {
            entity: Entity,
        }
        #[derive(EntityEvent)]
        #[entity_event(propagate)]
        struct Up {
            entity: Entity,
        }
        #[derive(EntityEvent)]
        #[entity_event(propagate, auto_propagate)]
        struct AutoUp {
            entity: Entity,
        }
        assert!(!about_entity::<Plain>());
        assert!(about_entity::<OfOne>());
        assert!(about_entity::<Up>());
        assert!(about_entity::<AutoUp>());
        assert!(
            !about_entity::<bevy_ecs::lifecycle::AddEvent>(),
            "lifecycle events go their own way"
        );
    }
}
