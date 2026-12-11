//! The core's events (docs/EDITOR.md, "Events"; docs/editor/API.md,
//! "Events"): what changed, by id. The core queues them while a call runs;
//! the editor's app takes them once per frame ([`crate::Editor::take_events`])
//! and triggers them for plugins' observers, so the core is never
//! re-entered from inside a call.

use std::collections::VecDeque;

use crate::{ApiError, EditorGrant, Plugin, SessionId};

/// One of the core's events: ids only; a plugin reads what changed with a
/// call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// `core.session_attached`: the session's id.
    SessionAttached { session: SessionId },
    /// `core.session_detached`.
    SessionDetached { session: SessionId },
    /// `core.session_lost`: its game stopped answering.
    SessionLost { session: SessionId },
    /// `core.edit_applied`: the log entry's number (`world.set`,
    /// `world.set_resource`, a replay's step).
    EditApplied { n: u32 },
    /// `core.edit_reverted`: `log.revert`, `log.revert_all`, a replay's
    /// step back.
    EditReverted { n: u32 },
}

impl Event {
    /// Its name, as commands are named.
    pub fn name(&self) -> &'static str {
        match self {
            Event::SessionAttached { .. } => "core.session_attached",
            Event::SessionDetached { .. } => "core.session_detached",
            Event::SessionLost { .. } => "core.session_lost",
            Event::EditApplied { .. } => "core.edit_applied",
            Event::EditReverted { .. } => "core.edit_reverted",
        }
    }
}

/// The core's events by name, with the grant hearing each needs: the grant
/// its read needs.
pub const EVENTS: [(&str, EditorGrant); 5] = [
    ("core.session_attached", EditorGrant::Read),
    ("core.session_detached", EditorGrant::Read),
    ("core.session_lost", EditorGrant::Read),
    ("core.edit_applied", EditorGrant::Read),
    ("core.edit_reverted", EditorGrant::Read),
];

/// The most events the core keeps for the app to take: past it, new ones
/// are dropped and counted ([`crate::Editor::take_dropped`]), so a flood
/// (`log.revert_all` of a long log) can't grow the editor's memory.
pub const MAX_QUEUED_EVENTS: usize = 1024;

/// Whether `plugin` may observe the event `name` (`core.edit_applied`):
/// `not_granted` if it lacks the grant the event's read needs. The app
/// checks it when it loads a plugin with an observer of the event.
pub fn may_observe(plugin: &Plugin, name: &str) -> Result<(), ApiError> {
    let Some(&(_, grant)) = EVENTS.iter().find(|(n, _)| *n == name) else {
        return Err(ApiError::new(
            "no_event",
            format!("`{name}` isn't one of the core's events"),
        ));
    };
    if plugin.has(grant) {
        Ok(())
    } else {
        Err(crate::grants::not_granted(
            plugin,
            grant,
            &format!("observing `{name}`"),
        ))
    }
}

/// The queue: oldest first, bounded.
#[derive(Default)]
pub(crate) struct Queue {
    events: VecDeque<Event>,
    dropped: u64,
}

impl Queue {
    pub(crate) fn push(&mut self, event: Event) {
        if self.events.len() < MAX_QUEUED_EVENTS {
            self.events.push_back(event);
        } else {
            self.dropped += 1;
        }
    }

    pub(crate) fn take(&mut self, max: usize) -> Vec<Event> {
        let n = max.min(self.events.len());
        self.events.drain(..n).collect()
    }

    pub(crate) fn take_dropped(&mut self) -> u64 {
        std::mem::take(&mut self.dropped)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A flood keeps the first [`MAX_QUEUED_EVENTS`], in order, and counts
    /// the rest; taking makes room again.
    #[test]
    fn the_queue_is_bounded() {
        let mut queue = Queue::default();
        for n in 1..=MAX_QUEUED_EVENTS as u32 + 10 {
            queue.push(Event::EditApplied { n });
        }
        assert_eq!(queue.take_dropped(), 10);
        assert_eq!(queue.take_dropped(), 0);
        let first = queue.take(3);
        assert_eq!(first, [1, 2, 3].map(|n| Event::EditApplied { n }).to_vec());
        let rest = queue.take(usize::MAX);
        assert_eq!(rest.len(), MAX_QUEUED_EVENTS - 3);
        assert_eq!(rest[0], Event::EditApplied { n: 4 });
        queue.push(Event::EditReverted { n: 1 });
        assert_eq!(queue.take(10), [Event::EditReverted { n: 1 }]);
    }

    #[test]
    fn observing_needs_read() {
        let blind = Plugin::new("blind", []);
        let reader = Plugin::new("reader", [EditorGrant::Read]);
        let editor = Plugin::new("editor", [EditorGrant::Edit]);
        for (name, _) in EVENTS {
            assert_eq!(may_observe(&blind, name).unwrap_err().code, "not_granted");
            assert!(may_observe(&reader, name).is_ok());
            assert!(may_observe(&editor, name).is_ok());
        }
        assert_eq!(
            may_observe(&reader, "core.nothing").unwrap_err().code,
            "no_event"
        );
    }
}
