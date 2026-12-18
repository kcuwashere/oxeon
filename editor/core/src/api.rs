//! The API's messages (`docs/editor/API.md`): plain data, one JSON form
//! each.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::EditorGrant;

/// The API level this editor implements.
pub const API_LEVEL: u32 = 0;

/// An error: a stable `code` plugins can match on, and a message for people.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiError {
    pub code: String,
    pub message: String,
    /// What the call did before it failed, if anything (`log.revert_all`:
    /// `{ "reverted": [LogEntry] }`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

impl ApiError {
    pub fn new(code: &str, message: impl Into<String>) -> ApiError {
        ApiError {
            code: code.to_owned(),
            message: message.into(),
            data: None,
        }
    }
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for ApiError {}

/// A session's id: given by the editor, never reused in one run of it.
pub type SessionId = u32;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SessionState {
    Attached,
    /// The game stopped answering.
    Lost,
}

/// One attached game.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Session {
    pub id: SessionId,
    pub address: String,
    /// The game's Bevy version, as `0.20`.
    pub bevy: String,
    pub read_only: bool,
    pub state: SessionState,
    /// The game's scene file, where kept edits go (`session.scene`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scene: Option<String>,
}

/// An entity: for this session only (`Entity::to_bits`, as BRP sends it),
/// or by its stable id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum EntityRef {
    Entity { entity: u64 },
    Id { id: String },
}

/// An entity's components, as `world.get` reads them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EntityData {
    pub entity: u64,
    /// As Bevy displays it: `12v0`.
    pub display: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// By full type path, as Bevy's reflection serializes them.
    pub components: Map<String, Value>,
    /// The components that couldn't be read, with the reason.
    pub skipped: Map<String, Value>,
}

/// An entity as `world.entities` lists it: what a hierarchy shows.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EntityRow {
    pub entity: u64,
    /// As Bevy displays it, and the command line takes it: `12v0`.
    pub display: String,
    /// Its stable id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// Its `Name`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The entity its `ChildOf` names.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<u64>,
}

/// `world.entities`' answer: a page of the rows, by index, of the first
/// [`crate::MAX_ENTITY_ROWS`], and how many more the game has.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Entities {
    pub rows: Vec<EntityRow>,
    /// The entities after `rows`: 0 when `rows` is the last page.
    pub truncated: u64,
}

/// `log.list`'s answer: a page of the edit log, oldest first.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LogPage {
    pub entries: Vec<LogEntry>,
    /// The entries after `entries`: 0 when it's the last page.
    pub truncated: u64,
}

/// The most items one call's page of a long list (`world.entities`,
/// `log.list`, `selection.get`) gives, and the default `limit`: about
/// 6 million fuel of a plugin's 10 million per call for `world.entities`'
/// rows, so a plugin reads a page and still has fuel to use it.
pub const MAX_PAGE: usize = 500;

/// `list`'s items from `offset` (default 0), at most `limit` of them
/// (default and at most [`MAX_PAGE`]), and how many come after them.
pub fn page<T>(mut list: Vec<T>, offset: Option<u64>, limit: Option<u64>) -> (Vec<T>, u64) {
    let len = list.len();
    let start = usize::try_from(offset.unwrap_or(0)).map_or(len, |o| o.min(len));
    let limit = limit.map_or(MAX_PAGE, |l| {
        usize::try_from(l).map_or(MAX_PAGE, |l| l.min(MAX_PAGE))
    });
    let end = start + limit.min(len - start);
    list.truncate(end);
    list.drain(..start);
    (list, (len - end) as u64)
}

/// A resource, as `world.get_resource` reads it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResourceData {
    /// Its full type path.
    pub resource: String,
    /// As Bevy's reflection serializes it.
    pub value: Value,
}

impl EditState {
    /// An edit that may still be in the game: `applied` or `unverified`.
    pub fn is_live(self) -> bool {
        matches!(self, EditState::Applied | EditState::Unverified)
    }
}

/// What became of an edit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EditState {
    /// In the game: the value read back after the next frame was the new one.
    Applied,
    /// The game's own systems wrote over it.
    Overwritten,
    /// Undone by `log.revert`.
    Reverted,
    /// Written, but the game stopped before the editor could read the value
    /// back: nobody knows whether it holds.
    Unverified,
}

/// What an entry of the edit log did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EditKind {
    /// `world.set`: a value written.
    #[default]
    Set,
    /// `world.spawn`: an entity spawned; reverting it despawns the entity.
    Spawn,
}

impl EditKind {
    /// As the entry and the events name it: `set`, `spawn`.
    pub fn name(self) -> &'static str {
        match self {
            EditKind::Set => "set",
            EditKind::Spawn => "spawn",
        }
    }
}

/// One entry of the edit log: what `world.set` changed, from what, to what,
/// or the entity `world.spawn` spawned. An edit of a component has
/// `entity` and `component`; one of a resource, `resource`; a spawn,
/// `entity` (the entity spawned last), its components in `new` and `old`
/// null.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LogEntry {
    /// From 1, never reused in one run of the editor.
    pub n: u32,
    /// `set` or `spawn` (entries without it are `set`s).
    #[serde(default)]
    pub kind: EditKind,
    pub session: SessionId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entity: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// The component's full type path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub component: Option<String>,
    /// The resource's full type path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resource: Option<String>,
    /// The path into the component's value, `.`-separated; none for all of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    pub old: Value,
    pub new: Value,
    pub state: EditState,
    /// Why the state is `unverified`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
    /// Written into the scene file by `log.keep`.
    #[serde(default, skip_serializing_if = "is_false")]
    pub kept: bool,
}

/// An entity moved into the scene file (`scene.move`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Moved {
    pub session: SessionId,
    /// The entity in the game.
    pub entity: u64,
    /// Its stable id, in the file and in the game.
    pub id: String,
    /// Its number in the file.
    pub number: u64,
    /// The components written, by full type path.
    pub components: Vec<String>,
    /// The components left out, with the reason: the game's code still has
    /// to give them.
    pub left: Map<String, Value>,
}

/// An edit a replay leaves out, and why: `code` is the error it met.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Skipped {
    pub n: u32,
    pub code: String,
    pub message: String,
}

/// A replay of the edit log, one edit at a time (`log.replay`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Replay {
    /// The game the edits are replayed into.
    pub session: SessionId,
    /// The entries replayed, by number, oldest first.
    pub edits: Vec<u32>,
    /// How many of `edits` are applied: the first `at`; 0 is the game as
    /// built.
    pub at: u32,
    /// The last edit applied, `edits[at - 1]`: the current one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current: Option<LogEntry>,
    /// The edits left out, in the order they were met.
    pub skipped: Vec<Skipped>,
}

/// A command's arguments' kinds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ArgKind {
    String,
    Integer,
    Entity,
    Session,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArgSpec {
    pub name: String,
    pub kind: ArgKind,
    #[serde(default, skip_serializing_if = "is_false")]
    pub optional: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub many: bool,
}

fn is_false(b: &bool) -> bool {
    !b
}

impl ArgSpec {
    pub fn new(name: &str, kind: ArgKind) -> ArgSpec {
        ArgSpec {
            name: name.to_owned(),
            kind,
            optional: false,
            many: false,
        }
    }

    pub fn optional(mut self) -> ArgSpec {
        self.optional = true;
        self
    }

    pub fn many(mut self) -> ArgSpec {
        self.many = true;
        self
    }
}

/// A command, as the command line and `command.list` know it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandSpec {
    /// `namespace.name`.
    pub name: String,
    pub summary: String,
    pub args: Vec<ArgSpec>,
}

/// A call as a message: `{ "call": "world.get", ... }`.
///
/// `command.register` names a plugin's function, so only a plugin makes it;
/// the core's own commands are registered from Rust
/// ([`crate::Editor::register`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "call")]
pub enum Call {
    #[serde(rename = "session.attach")]
    SessionAttach { address: String, token: String },
    #[serde(rename = "session.detach")]
    SessionDetach { session: SessionId },
    #[serde(rename = "session.list")]
    SessionList,
    #[serde(rename = "session.scene")]
    SessionScene { session: SessionId, path: String },
    #[serde(rename = "session.timing")]
    SessionTiming { session: SessionId },
    #[serde(rename = "world.get")]
    WorldGet {
        session: SessionId,
        entity: EntityRef,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        components: Option<Vec<String>>,
    },
    /// A page of the entities: `offset` (0) and `limit` ([`MAX_PAGE`]),
    /// as for `log.list` and `selection.get`.
    #[serde(rename = "world.entities")]
    WorldEntities {
        session: SessionId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        offset: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<u64>,
    },
    #[serde(rename = "world.get_resource")]
    WorldGetResource {
        session: SessionId,
        resource: String,
    },
    /// An entity's component (`entity` and `component`), or a resource.
    #[serde(rename = "world.set")]
    WorldSet {
        session: SessionId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        entity: Option<EntityRef>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        component: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        resource: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        field: Option<String>,
        value: Value,
    },
    /// Spawns an entity with `components`, by full type path, in the
    /// JSON `world.get` reads them in.
    #[serde(rename = "world.spawn")]
    WorldSpawn {
        session: SessionId,
        components: Map<String, Value>,
    },
    #[serde(rename = "log.list")]
    LogList {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        offset: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<u64>,
    },
    #[serde(rename = "log.revert")]
    LogRevert { n: u32 },
    #[serde(rename = "log.revert_all")]
    LogRevertAll,
    #[serde(rename = "log.keep")]
    LogKeep { n: u32 },
    #[serde(rename = "log.replay")]
    LogReplay { session: SessionId },
    #[serde(rename = "log.step")]
    LogStep,
    #[serde(rename = "log.back")]
    LogBack,
    #[serde(rename = "log.replay_state")]
    LogReplayState,
    #[serde(rename = "log.replay_end")]
    LogReplayEnd,
    #[serde(rename = "scene.move")]
    SceneMove {
        session: SessionId,
        entity: EntityRef,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
    },
    #[serde(rename = "command.list")]
    CommandList,
    #[serde(rename = "command.run")]
    CommandRun { line: String },
    /// A plugin's command: `handler` names a public function of the
    /// plugin's, taking nothing and returning nothing.
    #[serde(rename = "command.register")]
    CommandRegister { spec: CommandSpec, handler: String },
    /// The arguments of the plugin's command that runs.
    #[serde(rename = "command.args")]
    CommandArgs,
    /// The value (or the error) of the plugin's command that runs.
    #[serde(rename = "command.reply")]
    CommandReply {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        value: Option<Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<ApiError>,
    },
    /// A panel for the caller, in `dock`: its node's entity to parent to.
    #[serde(rename = "ui.panel")]
    UiPanel {
        name: String,
        title: String,
        dock: crate::Dock,
    },
    #[serde(rename = "ui.close")]
    UiClose { name: String },
    #[serde(rename = "ui.panels")]
    UiPanels,
    /// A theme of the caller's, checked for contrast.
    #[serde(rename = "theme.define")]
    ThemeDefine { name: String, tokens: crate::Tokens },
    #[serde(rename = "theme.set")]
    ThemeSet { name: String },
    #[serde(rename = "theme.get")]
    ThemeGet,
    #[serde(rename = "theme.list")]
    ThemeList,
    /// `entities` as `Entity::to_bits`; none selects nothing.
    #[serde(rename = "selection.set")]
    SelectionSet {
        session: SessionId,
        entities: Vec<u64>,
    },
    #[serde(rename = "selection.get")]
    SelectionGet {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        offset: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<u64>,
    },
}

impl Call {
    /// Its name, as its message has it (`world.get`).
    pub fn name(&self) -> String {
        serde_json::to_value(self)
            .ok()
            .and_then(|v| v["call"].as_str().map(str::to_owned))
            .unwrap_or_default()
    }

    /// The grants a plugin needs to make it (`docs/editor/API.md`,
    /// "Grants"). The editor checks them before the call starts, and again
    /// where it takes effect.
    pub fn needs(&self) -> &'static [EditorGrant] {
        use EditorGrant::{Edit, Read, Scene, Sessions};
        match self {
            Call::CommandList
            | Call::CommandRun { .. }
            | Call::CommandRegister { .. }
            | Call::CommandArgs
            | Call::CommandReply { .. } => &[],
            // Panels reach neither a game nor the machine.
            Call::UiPanel { .. } | Call::UiClose { .. } | Call::UiPanels => &[],
            // Nor do themes.
            Call::ThemeDefine { .. } | Call::ThemeSet { .. } | Call::ThemeGet | Call::ThemeList => {
                &[]
            }
            Call::SessionAttach { .. } | Call::SessionDetach { .. } => &[Sessions],
            Call::SessionScene { .. } => &[Scene],
            // Sessions name the games' addresses and scene files.
            Call::SessionList
            | Call::SessionTiming { .. }
            | Call::WorldGet { .. }
            | Call::WorldEntities { .. }
            | Call::WorldGetResource { .. }
            | Call::SelectionSet { .. }
            | Call::SelectionGet { .. }
            | Call::LogList { .. }
            | Call::LogReplayState => &[Read],
            Call::WorldSet { .. }
            | Call::WorldSpawn { .. }
            | Call::LogRevert { .. }
            | Call::LogRevertAll
            | Call::LogReplay { .. }
            | Call::LogStep
            | Call::LogBack
            | Call::LogReplayEnd => &[Edit],
            // Reads the game, writes the file.
            Call::LogKeep { .. } => &[Read, Scene],
            // Writes the file, and gives the entity its stable id in the game.
            Call::SceneMove { .. } => &[Edit, Scene],
        }
    }
}
