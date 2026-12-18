//! The core's events for plugins' observers (docs/EDITOR.md, "Events"):
//! each a Bevy event of the editor's world, which a plugin observes as a
//! mod observes a game's (`app.add_observer(on_edit)` with
//! `fn on_edit(e: On<EditApplied>)`). The core queues them while its calls
//! run; [`deliver`] triggers them once per frame, in order, before the
//! plugins' systems run. Only the editor triggers them
//! (`expose_host_event_to_mods`), and observing one needs the grant its
//! read needs, checked when the plugin loads ([`check_observers`]).

use bevy_app::{App, First};
use bevy_ecs::prelude::*;
use bevy_reflect::Reflect;
use oxeon::OxeonAppExt;
use oxeon_editor::{ApiError, Event as CoreEvent, Plugin};

use crate::Core;

/// The most events triggered in one frame: the rest wait for the next
/// frames, in order. (A plugin's observer runs once for each, within the
/// plugin's fuel and calls for the frame.)
pub const MAX_EVENTS_PER_FRAME: usize = 64;

/// `core.session_attached`: the session's id.
#[derive(Event, Reflect, Clone, Debug, Default, PartialEq)]
pub struct SessionAttached {
    pub session: u32,
}

/// `core.session_detached`.
#[derive(Event, Reflect, Clone, Debug, Default, PartialEq)]
pub struct SessionDetached {
    pub session: u32,
}

/// `core.session_lost`: its game stopped answering.
#[derive(Event, Reflect, Clone, Debug, Default, PartialEq)]
pub struct SessionLost {
    pub session: u32,
}

/// `core.edit_applied`: the edit log entry's number, and its kind: `set`
/// (`world.set`) or `spawn` (`world.spawn`).
#[derive(Event, Reflect, Clone, Debug, Default, PartialEq)]
pub struct EditApplied {
    pub n: u32,
    pub kind: String,
}

/// `core.edit_reverted`: the edit log entry's number, and its kind (a
/// `spawn` reverted is despawned).
#[derive(Event, Reflect, Clone, Debug, Default, PartialEq)]
pub struct EditReverted {
    pub n: u32,
    pub kind: String,
}

/// `core.events_dropped`: `n` events were dropped, more than the core
/// keeps waiting; heard first, before the events still waiting.
#[derive(Event, Reflect, Clone, Debug, Default, PartialEq)]
pub struct EventsDropped {
    pub n: u32,
}

/// `core.theme_changed`: the current theme changed (chosen or redefined);
/// `Res<editor::Theme>` already holds the new one. Fieldless: the theme is
/// the resource.
#[derive(Event, Reflect, Clone, Debug, Default, PartialEq)]
pub struct ThemeChanged {}

/// `core.selection_changed`: the selection changed; read it with
/// `selection.get`. Fieldless: the selection may be long.
#[derive(Event, Reflect, Clone, Debug, Default, PartialEq)]
pub struct SelectionChanged {}

/// Each event's name in plugins' code, and in the API.
const NAMES: [(&str, &str); 8] = [
    ("SessionAttached", "core.session_attached"),
    ("SessionDetached", "core.session_detached"),
    ("SessionLost", "core.session_lost"),
    ("EditApplied", "core.edit_applied"),
    ("EditReverted", "core.edit_reverted"),
    ("EventsDropped", "core.events_dropped"),
    ("ThemeChanged", "core.theme_changed"),
    ("SelectionChanged", "core.selection_changed"),
];

/// Gives plugins the events, and delivers them each frame.
pub(crate) fn add(app: &mut App) {
    app.expose_host_event_to_mods::<SessionAttached>()
        .expose_host_event_to_mods::<SessionDetached>()
        .expose_host_event_to_mods::<SessionLost>()
        .expose_host_event_to_mods::<EditApplied>()
        .expose_host_event_to_mods::<EditReverted>()
        .expose_host_event_to_mods::<EventsDropped>()
        .expose_host_event_to_mods::<ThemeChanged>()
        .expose_host_event_to_mods::<SelectionChanged>()
        // After observers' calls waiting on the machine are polled: one
        // ending this frame hears this frame's events.
        .add_systems(First, deliver.after(oxeon::resume_observers));
}

/// Triggers the events the core queued, oldest first, at most
/// [`MAX_EVENTS_PER_FRAME`]. Taken before any is triggered, so an
/// observer's calls (which borrow the core) never meet the queue half
/// read. Meanwhile the core refuses observers' calls that would make
/// events (`in_event`), so no observer's call makes another event.
pub(crate) fn deliver(world: &mut World) {
    let events = world
        .resource_mut::<Core>()
        .editor
        .take_events(MAX_EVENTS_PER_FRAME);
    if events.is_empty() {
        return;
    }
    world.resource_mut::<Core>().editor.set_delivering(true);
    for event in events {
        match event {
            CoreEvent::EventsDropped { n } => {
                bevy_log::warn!(
                    "{n} editor events were dropped, more than {} waiting: plugins that missed them read the state again (`log.list`, `session.list`)",
                    oxeon_editor::events::MAX_QUEUED_EVENTS
                );
                world.trigger(EventsDropped { n });
            }
            CoreEvent::SessionAttached { session } => world.trigger(SessionAttached { session }),
            CoreEvent::SessionDetached { session } => world.trigger(SessionDetached { session }),
            CoreEvent::SessionLost { session } => world.trigger(SessionLost { session }),
            CoreEvent::EditApplied { n, kind } => world.trigger(EditApplied {
                n,
                kind: kind.name().to_owned(),
            }),
            CoreEvent::EditReverted { n, kind } => world.trigger(EditReverted {
                n,
                kind: kind.name().to_owned(),
            }),
            CoreEvent::ThemeChanged => world.trigger(ThemeChanged {}),
            CoreEvent::SelectionChanged => world.trigger(SelectionChanged {}),
        }
    }
    world.resource_mut::<Core>().editor.set_delivering(false);
}

/// Refuses `plugin` (`not_granted`) if one of its functions observes one
/// of the core's events it may not hear. A plugin's own type named as one
/// of them (`mine::EditApplied`, or `EditApplied` at its root) is its own:
/// the compiler names it `crate::..`, which no core event's name matches.
pub(crate) fn check_observers(
    plugin: &Plugin,
    compiled: &oxeon_compiler::Compiled,
) -> Result<(), ApiError> {
    for system in &compiled.systems {
        for param in &system.params {
            if let oxeon_compiler::SystemParam::On { ty, .. } = param
                && let Some((_, name)) = NAMES.iter().find(|(t, _)| t == ty)
            {
                oxeon_editor::events::may_observe(plugin, name)?;
            }
        }
    }
    Ok(())
}
