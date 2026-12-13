//! The selection (`docs/editor/API.md`, "The selection"): the entities of
//! one session the user works on, which panels follow. The editor's state:
//! setting it sends nothing to the game.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use serde_json::Value;

use crate::{ApiError, Editor, EditorGrant, Event, SessionId, page};

/// The most entities selected at once: as many as `world.entities` lists.
/// A request is checked against it before duplicates are dropped.
pub const MAX_SELECTION: usize = crate::MAX_ENTITY_ROWS;

/// The selection: `entities` as `Entity::to_bits`, first the one a panel
/// showing one entity shows; no `session` when none is selected.
/// `selection.get` answers with a page of it, and `truncated`
/// ([`Editor::selection_page`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Selection {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<SessionId>,
    pub entities: Vec<u64>,
}

impl Editor {
    /// `selection.get`.
    pub fn selection(&self) -> &Selection {
        &self.selection
    }

    /// `selection.get`'s and `selection.set`'s answer: the selection with a
    /// page of its entities ([`page`]), and `truncated`, how many come
    /// after them.
    pub fn selection_page(&self, offset: Option<u64>, limit: Option<u64>) -> Value {
        let (entities, truncated) = page(self.selection.entities.clone(), offset, limit);
        let mut answer = serde_json::to_value(Selection {
            session: self.selection.session,
            entities,
        })
        .unwrap_or_default();
        answer["truncated"] = truncated.into();
        answer
    }

    /// `selection.set` and `core.select`: `entities` of `session` become
    /// the selection (none: nothing selected), each once, in order. A
    /// change queues `core.selection_changed`.
    pub fn select(
        &mut self,
        session: SessionId,
        mut entities: Vec<u64>,
    ) -> Result<&Selection, ApiError> {
        self.need(EditorGrant::Read, "`selection.set`")?;
        self.index(session)?;
        // The request's length, before duplicates go: a long list costs
        // its dedupe whatever it holds.
        if entities.len() > MAX_SELECTION {
            return Err(ApiError::new(
                "bad_argument",
                format!(
                    "{} entities can't be selected at once; at most {MAX_SELECTION} can",
                    entities.len()
                ),
            ));
        }
        let mut seen = HashSet::new();
        entities.retain(|e| seen.insert(*e));
        let selection = match entities.is_empty() {
            true => Selection::default(),
            false => Selection {
                session: Some(session),
                entities,
            },
        };
        if selection != self.selection {
            self.not_in_event("`selection.set`")?;
            self.selection = selection;
            self.events.push(Event::SelectionChanged);
        }
        Ok(&self.selection)
    }

    /// Selects nothing if the selection is `session`'s (it's detached).
    pub(crate) fn unselect_session(&mut self, session: SessionId) {
        if self.selection.session == Some(session) {
            self.selection = Selection::default();
            self.events.push(Event::SelectionChanged);
        }
    }
}
