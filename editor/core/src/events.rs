//! The core's events (docs/EDITOR.md, "Events"; docs/editor/API.md,
//! "Events"): what changed, by id. The core queues them while a call runs;
//! the editor's app takes them once per frame ([`crate::Editor::take_events`])
//! and triggers them for plugins' observers, so the core is never
//! re-entered from inside a call.

use std::collections::VecDeque;

use crate::{ApiError, EditKind, EditorGrant, Plugin, SessionId};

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
    /// `core.edit_applied`: the log entry's number and kind (`world.set`,
    /// `world.set_resource`, `world.spawn`, a replay's step).
    EditApplied { n: u32, kind: EditKind },
    /// `core.edit_reverted`: `log.revert`, `log.revert_all`, a replay's
    /// step back.
    EditReverted { n: u32, kind: EditKind },
    /// `core.events_dropped`: `n` events were dropped since the last
    /// take, the queue being full; taken first, before the events still
    /// queued (which are older than those dropped).
    EventsDropped { n: u32 },
    /// `core.theme_changed`: the current theme changed, chosen
    /// (`theme.set`, `:theme`) or redefined; read `editor::Theme` again.
    ThemeChanged,
    /// `core.selection_changed`: read `selection.get`.
    SelectionChanged,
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
            Event::EventsDropped { .. } => "core.events_dropped",
            Event::ThemeChanged => "core.theme_changed",
            Event::SelectionChanged => "core.selection_changed",
        }
    }

    /// An event of the edit log: the first dropped when the queue is full.
    fn is_edit(&self) -> bool {
        matches!(self, Event::EditApplied { .. } | Event::EditReverted { .. })
    }
}

/// The core's events by name, with the grant hearing each needs: the grant
/// its read needs (`None`: none, as `theme.get` needs none).
pub const EVENTS: [(&str, Option<EditorGrant>); 8] = [
    ("core.session_attached", Some(EditorGrant::Read)),
    ("core.session_detached", Some(EditorGrant::Read)),
    ("core.session_lost", Some(EditorGrant::Read)),
    ("core.edit_applied", Some(EditorGrant::Read)),
    ("core.edit_reverted", Some(EditorGrant::Read)),
    ("core.events_dropped", Some(EditorGrant::Read)),
    ("core.theme_changed", None),
    ("core.selection_changed", Some(EditorGrant::Read)),
];

/// The most events the core keeps for the app to take: past it, the edit
/// log's events are dropped first (the newest), a session's only when no
/// edit's is left to drop, and counted (`core.events_dropped`), so a flood
/// (`log.revert_all` of a long log) can't grow the editor's memory, and a
/// session's events (rare, and not read back from the log) still arrive.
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
    match grant {
        Some(grant) if !plugin.has(grant) => Err(crate::grants::not_granted(
            plugin,
            grant,
            &format!("observing `{name}`"),
        )),
        _ => Ok(()),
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
        if self.events.len() >= MAX_QUEUED_EVENTS {
            self.dropped += 1;
            // A session's event takes the place of the newest edit's.
            match self.events.iter().rposition(Event::is_edit) {
                Some(i) if !event.is_edit() => {
                    self.events.remove(i);
                }
                _ => return,
            }
        }
        self.events.push_back(event);
    }

    /// The oldest `max` events at most: `core.events_dropped` first if
    /// some were dropped since the last take.
    pub(crate) fn take(&mut self, max: usize) -> Vec<Event> {
        let mut taken = Vec::new();
        if self.dropped > 0 && max > 0 {
            let n = u32::try_from(std::mem::take(&mut self.dropped)).unwrap_or(u32::MAX);
            taken.push(Event::EventsDropped { n });
        }
        let n = (max - taken.len()).min(self.events.len());
        taken.extend(self.events.drain(..n));
        taken
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A flood keeps the first [`MAX_QUEUED_EVENTS`], in order, and counts
    /// the rest, said first by the next take; taking makes room again.
    #[test]
    fn the_queue_is_bounded() {
        let mut queue = Queue::default();
        for n in 1..=MAX_QUEUED_EVENTS as u32 + 10 {
            queue.push(Event::EditApplied {
                n,
                kind: EditKind::Set,
            });
        }
        let first = queue.take(3);
        assert_eq!(
            first,
            [
                Event::EventsDropped { n: 10 },
                Event::EditApplied {
                    n: 1,
                    kind: EditKind::Set
                },
                Event::EditApplied {
                    n: 2,
                    kind: EditKind::Set
                }
            ]
        );
        let rest = queue.take(usize::MAX);
        assert_eq!(rest.len(), MAX_QUEUED_EVENTS - 2);
        assert_eq!(
            rest[0],
            Event::EditApplied {
                n: 3,
                kind: EditKind::Set
            }
        );
        queue.push(Event::EditReverted {
            n: 1,
            kind: EditKind::Set,
        });
        assert_eq!(
            queue.take(10),
            [Event::EditReverted {
                n: 1,
                kind: EditKind::Set
            }]
        );
        assert!(queue.take(0).is_empty());
    }

    /// A full queue drops the newest edit event for a session's, keeping
    /// the order of the rest; full of sessions' events, it drops the new
    /// one.
    #[test]
    fn a_full_queue_keeps_sessions_events() {
        let mut queue = Queue::default();
        queue.push(Event::SessionAttached { session: 1 });
        for n in 1..MAX_QUEUED_EVENTS as u32 + 5 {
            queue.push(Event::EditApplied {
                n,
                kind: EditKind::Set,
            });
        }
        queue.push(Event::SessionLost { session: 1 });
        queue.push(Event::EditReverted {
            n: 1,
            kind: EditKind::Set,
        });
        let taken = queue.take(usize::MAX);
        assert_eq!(taken.len(), MAX_QUEUED_EVENTS + 1);
        // 5 edits dropped as they came, 1 for the lost session, the
        // revert as it came.
        assert_eq!(taken[0], Event::EventsDropped { n: 7 });
        assert_eq!(taken[1], Event::SessionAttached { session: 1 });
        assert_eq!(
            taken[2],
            Event::EditApplied {
                n: 1,
                kind: EditKind::Set
            }
        );
        let last = MAX_QUEUED_EVENTS as u32 - 2;
        assert_eq!(
            taken[MAX_QUEUED_EVENTS - 1],
            Event::EditApplied {
                n: last,
                kind: EditKind::Set
            }
        );
        assert_eq!(taken[MAX_QUEUED_EVENTS], Event::SessionLost { session: 1 });

        for session in 0..MAX_QUEUED_EVENTS as u32 + 1 {
            queue.push(Event::SessionDetached { session });
        }
        let taken = queue.take(usize::MAX);
        assert_eq!(taken[0], Event::EventsDropped { n: 1 });
        assert_eq!(taken.len(), MAX_QUEUED_EVENTS + 1);
        assert_eq!(
            taken[MAX_QUEUED_EVENTS],
            Event::SessionDetached {
                session: MAX_QUEUED_EVENTS as u32 - 1
            }
        );
    }

    #[test]
    fn observing_needs_read() {
        let blind = Plugin::new("blind", []);
        let reader = Plugin::new("reader", [EditorGrant::Read]);
        let editor = Plugin::new("editor", [EditorGrant::Edit]);
        for (name, grant) in EVENTS {
            if grant.is_none() {
                // `core.theme_changed`: as `theme.get`, no grant.
                assert!(may_observe(&blind, name).is_ok());
                continue;
            }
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
