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

/// `core.edit_applied`: the edit log entry's number.
#[derive(Event, Reflect, Clone, Debug, Default, PartialEq)]
pub struct EditApplied {
    pub n: u32,
}

/// `core.edit_reverted`: the edit log entry's number.
#[derive(Event, Reflect, Clone, Debug, Default, PartialEq)]
pub struct EditReverted {
    pub n: u32,
}

/// Each event's name in plugins' code, and in the API.
const NAMES: [(&str, &str); 5] = [
    ("SessionAttached", "core.session_attached"),
    ("SessionDetached", "core.session_detached"),
    ("SessionLost", "core.session_lost"),
    ("EditApplied", "core.edit_applied"),
    ("EditReverted", "core.edit_reverted"),
];

/// Gives plugins the events, and delivers them each frame.
pub(crate) fn add(app: &mut App) {
    app.expose_host_event_to_mods::<SessionAttached>()
        .expose_host_event_to_mods::<SessionDetached>()
        .expose_host_event_to_mods::<SessionLost>()
        .expose_host_event_to_mods::<EditApplied>()
        .expose_host_event_to_mods::<EditReverted>()
        .add_systems(First, deliver);
}

/// Triggers the events the core queued, oldest first, at most
/// [`MAX_EVENTS_PER_FRAME`]. Taken before any is triggered, so an
/// observer's calls (which borrow the core) never meet the queue half
/// read; the events those calls queue come in a later frame.
fn deliver(world: &mut World) {
    let (events, dropped) = {
        let mut core = world.resource_mut::<Core>();
        (
            core.editor.take_events(MAX_EVENTS_PER_FRAME),
            core.editor.take_dropped(),
        )
    };
    if dropped > 0 {
        bevy_log::warn!(
            "{dropped} editor events were dropped, more than {} waiting: plugins that missed them read the state again (`log.list`, `session.list`)",
            oxeon_editor::events::MAX_QUEUED_EVENTS
        );
    }
    for event in events {
        match event {
            CoreEvent::SessionAttached { session } => world.trigger(SessionAttached { session }),
            CoreEvent::SessionDetached { session } => world.trigger(SessionDetached { session }),
            CoreEvent::SessionLost { session } => world.trigger(SessionLost { session }),
            CoreEvent::EditApplied { n } => world.trigger(EditApplied { n }),
            CoreEvent::EditReverted { n } => world.trigger(EditReverted { n }),
        }
    }
}

/// Refuses `plugin` (`not_granted`) if one of its functions observes one
/// of the core's events it may not hear.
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
