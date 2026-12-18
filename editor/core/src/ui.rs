//! The UI's calls (`docs/editor/API.md`, "UI"): panels, each a node the
//! core keeps in a dock for a plugin (or the user), named in its
//! namespace. The core keeps what panels there are; the editor's app makes
//! their nodes ([`Editor::take_ui_changes`]), each panel's `entity` given
//! by the app ([`Editor::set_ui_entities`]).

use std::collections::BTreeMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{ApiError, Editor, grants, line, to_json};

/// Where a panel goes: beside the centre, or above the command line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Dock {
    Left,
    Right,
    Bottom,
}

/// A panel: `entity` is the node its plugin parents its own to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Panel {
    pub name: String,
    pub title: String,
    pub dock: Dock,
    pub entity: u64,
    pub shown: bool,
}

/// What changed in the panels since the app last asked, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UiChange {
    /// A new panel, of the plugin `owner` (`None`: the user's).
    Opened {
        panel: Panel,
        owner: Option<String>,
    },
    /// The panel whose node is `entity` is gone, with what's in it.
    Closed {
        entity: u64,
    },
    Shown {
        entity: u64,
        shown: bool,
    },
}

/// The longest title a panel may have, in bytes.
pub const MAX_TITLE: usize = 256;

/// The longest name a panel may have (`namespace.name`), in bytes.
pub const MAX_PANEL_NAME: usize = 64;

/// The most panels a plugin may have at once (the user's aren't limited).
pub const MAX_PANELS: usize = 16;

/// Gives a new entity of the app's world, as its bits.
pub type Entities = Arc<dyn Fn() -> u64 + Send + Sync>;

#[derive(Default)]
pub(crate) struct Ui {
    /// By name.
    panels: BTreeMap<String, Entry>,
    changes: Vec<UiChange>,
    entities: Option<Entities>,
}

struct Entry {
    panel: Panel,
    /// The plugin's name; `None`: the user's.
    owner: Option<String>,
}

impl Editor {
    /// How the app gives each new panel its node's entity. Without it, the
    /// core has no UI: `ui.panel` is `unavailable`.
    pub fn set_ui_entities(&mut self, entities: Entities) {
        self.ui.entities = Some(entities);
    }

    /// What changed in the panels since the last time, for the app to make
    /// in its world.
    pub fn take_ui_changes(&mut self) -> Vec<UiChange> {
        std::mem::take(&mut self.ui.changes)
    }

    /// The panels, by name (`ui.panels`).
    pub fn panels(&self) -> Vec<Panel> {
        self.ui.panels.values().map(|e| e.panel.clone()).collect()
    }

    /// The plugin making the call (whose code runs), if a plugin's.
    fn ui_caller(&self) -> Option<String> {
        self.callers.last().map(|p| p.name().to_owned())
    }

    /// `name` in the caller's namespace (a name alone is put in it):
    /// `bad_name` outside it. The user's calls may name any.
    fn panel_name(&self, call: &str, name: &str) -> Result<String, ApiError> {
        let Some(plugin) = self.ui_caller() else {
            return Ok(name.to_owned());
        };
        let namespace = grants::namespace(&plugin);
        let name = if name.contains('.') {
            name.to_owned()
        } else {
            format!("{namespace}.{name}")
        };
        let (given, _) = name.split_once('.').expect("has a dot");
        if given != namespace || namespace == "core" {
            return Err(ApiError::new(
                "bad_name",
                format!(
                    "plugin `{plugin}` names its panels in its own namespace, `{namespace}.`, never another's or `core.`: `{call}` of `{name}` isn't in it"
                ),
            ));
        }
        Ok(name)
    }

    /// `ui.panel`: a new panel in `dock`, shown, replacing the caller's own
    /// of that name.
    pub fn open_panel(&mut self, name: &str, title: &str, dock: Dock) -> Result<Panel, ApiError> {
        let name = self.panel_name("ui.panel", name)?;
        if name.len() > MAX_PANEL_NAME {
            return Err(ApiError::new(
                "bad_name",
                format!(
                    "a panel's name takes at most {MAX_PANEL_NAME} bytes, and this one {}",
                    name.len()
                ),
            ));
        }
        if !line::valid_name(&name) {
            return Err(ApiError::new(
                "bad_name",
                format!("`{name}` isn't `namespace.name` (lowercase letters, digits and `_`)"),
            ));
        }
        if title.len() > MAX_TITLE {
            return Err(ApiError::new(
                "bad_argument",
                format!(
                    "a panel's title takes at most {MAX_TITLE} bytes, and this one {}",
                    title.len()
                ),
            ));
        }
        if title.chars().any(line::hidden) {
            return Err(ApiError::new(
                "bad_argument",
                format!(
                    "a panel's title is shown as it is, so it can't hold control, bidirectional or zero-width characters, and `{}` does",
                    line::printable(title)
                ),
            ));
        }
        let owner = self.ui_caller();
        if let Some(entry) = self.ui.panels.get(&name)
            && entry.owner != owner
        {
            return Err(ApiError::new(
                "taken",
                format!(
                    "the panel `{name}` is {}'s",
                    entry
                        .owner
                        .as_deref()
                        .map_or("the user".to_owned(), |o| format!("plugin `{o}`"))
                ),
            ));
        }
        if let Some(plugin) = &owner
            && !self.ui.panels.contains_key(&name)
            && self
                .ui
                .panels
                .values()
                .filter(|e| e.owner.as_ref() == Some(plugin))
                .count()
                >= MAX_PANELS
        {
            return Err(ApiError::new(
                "too_many_panels",
                format!("plugin `{plugin}` has {MAX_PANELS} panels, the most it may have"),
            ));
        }
        let Some(entities) = self.ui.entities.clone() else {
            return Err(ApiError::new(
                "unavailable",
                "this editor has no UI: panels need the editor's app",
            ));
        };
        if let Some(old) = self.ui.panels.remove(&name) {
            self.ui.changes.push(UiChange::Closed {
                entity: old.panel.entity,
            });
        }
        let panel = Panel {
            name: name.clone(),
            title: title.to_owned(),
            dock,
            entity: entities(),
            shown: true,
        };
        self.ui.changes.push(UiChange::Opened {
            panel: panel.clone(),
            owner: owner.clone(),
        });
        self.ui.panels.insert(
            name,
            Entry {
                panel: panel.clone(),
                owner,
            },
        );
        Ok(panel)
    }

    /// `ui.close`: the caller's panel `name` goes, with what's in it.
    pub fn close_panel(&mut self, name: &str) -> Result<(), ApiError> {
        let name = self.panel_name("ui.close", name)?;
        match self.ui.panels.get(&name) {
            // (A plugin's names are in its namespace, which is its alone.)
            Some(_) => {
                let entry = self.ui.panels.remove(&name).expect("there");
                self.ui.changes.push(UiChange::Closed {
                    entity: entry.panel.entity,
                });
                Ok(())
            }
            None => Err(no_panel(&name)),
        }
    }

    /// `plugin` is unloaded, or about to be reloaded: its panels go (with
    /// their nodes), and so do the commands it registered. A reloaded
    /// plugin makes its panels and registers its commands again, those it
    /// still wants. The app calls this once the old version is out of the
    /// world, before the new one runs.
    pub fn plugin_unloaded(&mut self, plugin: &str) {
        self.close_panels_of(plugin);
        let namespace = crate::grants::namespace(plugin);
        self.commands
            .retain(|_, command| command.owner.as_deref() != Some(namespace.as_str()));
    }

    /// Closes every panel of `plugin`'s: it was refused or failed.
    pub fn close_panels_of(&mut self, plugin: &str) {
        let names: Vec<String> = self
            .ui
            .panels
            .iter()
            .filter(|(_, e)| e.owner.as_deref() == Some(plugin))
            .map(|(name, _)| name.clone())
            .collect();
        for name in names {
            let entry = self.ui.panels.remove(&name).expect("there");
            self.ui.changes.push(UiChange::Closed {
                entity: entry.panel.entity,
            });
        }
    }

    /// `:show` and `:hide`: the user's only.
    pub(crate) fn show_panel(&mut self, name: &str, shown: bool) -> Result<Value, ApiError> {
        self.user_only(if shown { "`core.show`" } else { "`core.hide`" })?;
        let entry = self.ui.panels.get_mut(name).ok_or_else(|| no_panel(name))?;
        if entry.panel.shown != shown {
            entry.panel.shown = shown;
            self.ui.changes.push(UiChange::Shown {
                entity: entry.panel.entity,
                shown,
            });
        }
        Ok(to_json(&entry.panel))
    }
}

fn no_panel(name: &str) -> ApiError {
    ApiError::new("no_panel", format!("there's no panel `{name}`"))
}
