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
use oxeon_compiler::SystemInfo;

use crate::bindings::OxeonBindings;
use crate::bridge::LoadedMod;

/// Typed access to the game's events of one type.
#[derive(Clone, Copy)]
pub(crate) struct EventFns {
    /// Spawns a mod's observer of this event type; its entity.
    pub observe: fn(&mut World, &OxeonBindings, &Arc<LoadedMod>, &SystemInfo) -> Entity,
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
            observe: |world, bindings, m, system| {
                let observer = crate::systems::observer::<E>(world, bindings, m, system);
                world.spawn(observer).id()
            },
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

/// Spawns the mod's observer `system` of lifecycle event `kind` on
/// `components`; its entity.
pub(crate) fn observe_lifecycle(
    world: &mut World,
    bindings: &OxeonBindings,
    m: &Arc<LoadedMod>,
    system: &SystemInfo,
    kind: Lifecycle,
    components: Vec<bevy_ecs::component::ComponentId>,
) -> Entity {
    use crate::systems::lifecycle_observer as o;
    let observer = match kind {
        Lifecycle::Add => o::<Add<()>>(world, bindings, m, system),
        Lifecycle::Insert => o::<Insert<()>>(world, bindings, m, system),
        Lifecycle::Discard => o::<Discard<()>>(world, bindings, m, system),
        Lifecycle::Remove => o::<Remove<()>>(world, bindings, m, system),
        Lifecycle::Despawn => o::<Despawn<()>>(world, bindings, m, system),
    };
    world.spawn(observer.with_components(components)).id()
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
