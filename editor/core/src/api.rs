//! The API's messages (`docs/editor/API.md`): plain data, one JSON form
//! each.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// The API level this editor implements.
pub const API_LEVEL: u32 = 0;

/// An error: a stable `code` plugins can match on, and a message for people.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiError {
    pub code: String,
    pub message: String,
}

impl ApiError {
    pub fn new(code: &str, message: impl Into<String>) -> ApiError {
        ApiError {
            code: code.to_owned(),
            message: message.into(),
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// By full type path, as Bevy's reflection serializes them.
    pub components: Map<String, Value>,
    /// The components that couldn't be read, with the reason.
    pub skipped: Map<String, Value>,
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
/// `command.register` names a plugin's function, so it comes with plugins;
/// the core's own commands are registered from Rust.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "call")]
pub enum Call {
    #[serde(rename = "session.attach")]
    SessionAttach { address: String, token: String },
    #[serde(rename = "session.detach")]
    SessionDetach { session: SessionId },
    #[serde(rename = "session.list")]
    SessionList,
    #[serde(rename = "session.timing")]
    SessionTiming { session: SessionId },
    #[serde(rename = "world.get")]
    WorldGet {
        session: SessionId,
        entity: EntityRef,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        components: Option<Vec<String>>,
    },
    #[serde(rename = "command.list")]
    CommandList,
    #[serde(rename = "command.run")]
    CommandRun { line: String },
}
