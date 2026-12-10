//! What the Oxeon editor and the companion plugin in a game both know.
//!
//! The wire between them is Bevy's remote protocol (BRP: JSON-RPC over
//! HTTP), served by the companion with the checks of
//! `docs/editor/API.md` ("The companion"). This crate has no Bevy in it, so
//! the editor can speak to games built with any Bevy version.

use serde::{Deserialize, Serialize};

/// The companion's protocol version, which `oxeon.hello` reports.
pub const PROTOCOL: u32 = 0;

/// The port the companion listens on by default (BRP's).
pub const DEFAULT_PORT: u16 = 15702;

/// The environment variable a game's editor token comes from.
pub const TOKEN_ENV: &str = "OXEON_EDITOR_TOKEN";

/// The environment variable the companion's port comes from, when the game
/// doesn't set one ([`DEFAULT_PORT`] without either; 0 for any free one).
pub const PORT_ENV: &str = "OXEON_EDITOR_PORT";

/// The method the editor attaches with: it checks the token and reports
/// the game's versions ([`Hello`]).
pub const HELLO_METHOD: &str = "oxeon.hello";

/// The type path of the companion's `StableId` component (scene files keep
/// it, so the companion's crate keeps its name for every Bevy version).
pub const STABLE_ID_TYPE_PATH: &str = "oxeon_editor_companion::StableId";

/// The largest request body the companion reads.
pub const MAX_REQUEST: usize = 1 << 20;

/// `oxeon.hello`'s answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hello {
    /// [`PROTOCOL`] of the companion.
    pub protocol: u32,
    /// The game's Bevy version, major and minor (`0.20`).
    pub bevy: String,
}
