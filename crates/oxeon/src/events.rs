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
    /// A mod's observer of this event type, to spawn.
    pub observe: fn(&mut World, &OxeonBindings, &Arc<LoadedMod>, &SystemInfo) -> Observer,
    /// Whether the event is about an entity (Bevy's `EntityEvent`), so an
    /// observer of one entity runs for it.
    pub about_entity: bool,
    /// Whether `trigger` would work: the value makes an event.
    pub check: fn(&dyn PartialReflect) -> bool,
    /// Triggers an event built from a reflected value (a mod's
    /// `commands.trigger(..)`); false if it doesn't convert.
    pub trigger: fn(&mut World, &dyn PartialReflect) -> bool,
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
/// as it crosses: the mod's bytes, keyed as mods' own messages are
/// ([`crate::messages::ModMessages::key`]), so every mod that declares the
/// same event, laid out the same, observes it.
#[derive(Event)]
pub(crate) struct ModEvent {
    pub key: String,
    pub bytes: Vec<u8>,
}

/// How deep mods' triggers may nest: an observer triggering an event
/// whose observer triggers one, and so on. One that triggers what it
/// observes would never end (Rust's overflows the stack).
pub(crate) const MAX_TRIGGER_DEPTH: u32 = 64;

/// How many events mods may trigger in a frame, all together: an
/// observer triggering two events for each it observes would double
/// them at each level, within [`MAX_TRIGGER_DEPTH`].
pub(crate) const MAX_TRIGGERS_PER_FRAME: u32 = 10_000;

/// Where mods' triggers are: how deep the one running now is nested,
/// and how many there were this frame.
#[derive(Resource, Default)]
pub(crate) struct ModTriggers {
    /// 0 outside events mods triggered; 1 inside the observers of one; ..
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
        }) = info.params.first()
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
                crate::components::own_type(ty, layout)?;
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

    /// The mod's observer `info` of it, to spawn.
    pub fn observer(
        &self,
        world: &mut World,
        bindings: &OxeonBindings,
        m: &Arc<LoadedMod>,
        info: &SystemInfo,
    ) -> Observer {
        use crate::systems::lifecycle_observer as o;
        match self {
            Observes::Game(fns) => (fns.observe)(world, bindings, m, info),
            Observes::Lifecycle(kind, components) => match kind {
                Lifecycle::Add => o::<Add<()>>(world, bindings, m, info),
                Lifecycle::Insert => o::<Insert<()>>(world, bindings, m, info),
                Lifecycle::Discard => o::<Discard<()>>(world, bindings, m, info),
                Lifecycle::Remove => o::<Remove<()>>(world, bindings, m, info),
                Lifecycle::Despawn => o::<Despawn<()>>(world, bindings, m, info),
            }
            .with_components(components.iter().copied()),
            Observes::Own(key) => {
                crate::systems::own_observer(world, bindings, m, info, key.clone())
            }
        }
    }
}

/// How many entities' observers a mod may have at once, all together: a
/// system observing an entity each frame would otherwise add observers
/// without end (as Rust's would).
pub(crate) const MAX_ENTITY_OBSERVERS: usize = 10_000;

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
                let Some(SystemParam::On { ty, .. }) = info.params.first() else {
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
}
