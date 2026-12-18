//! What the Oxeon editor and the companion plugin in a game both know.
//!
//! The wire between them is Bevy's remote protocol (BRP: JSON-RPC over
//! HTTP), served by the companion with the checks of
//! `docs/editor/API.md` ("The companion"). This crate has no Bevy in it, so
//! the editor can speak to games built with any Bevy version.

use serde::{Deserialize, Serialize};

pub mod auth;

/// The companion's protocol version, which `oxeon.hello` reports. 1: each
/// request and answer signed with the token ([`auth`]), which no longer
/// goes over the wire (0 sent it as `Bearer`).
pub const PROTOCOL: u32 = 1;

/// The port the companion listens on by default (BRP's).
pub const DEFAULT_PORT: u16 = 15702;

/// The environment variable a game's editor token comes from.
pub const TOKEN_ENV: &str = "OXEON_EDITOR_TOKEN";

/// The longest token the editor sends and the companion takes.
pub const MAX_TOKEN_LEN: usize = 256;

/// Whether `token` can be a token: 1 to [`MAX_TOKEN_LEN`] printable ASCII
/// characters other than the space. It goes into an HTTP header as it is,
/// so nothing else may be in it (a line break would end the header).
pub fn is_token(token: &str) -> bool {
    (1..=MAX_TOKEN_LEN).contains(&token.len()) && token.bytes().all(|b| b.is_ascii_graphic())
}

/// The environment variable the companion's port comes from, when the game
/// doesn't set one ([`DEFAULT_PORT`] without either; 0 for any free one).
pub const PORT_ENV: &str = "OXEON_EDITOR_PORT";

/// The method the editor attaches with: it checks the token and reports
/// the game's versions ([`Hello`]).
pub const HELLO_METHOD: &str = "oxeon.hello";

/// The method that reads the game's time per frame ([`Timing`]).
pub const TIMING_METHOD: &str = "oxeon.timing";

/// The method that translates a value from `world.get`'s JSON to the RON of
/// the game's scene files: `{ type_path, value }`, or `{ type_path, entity }`
/// for the entity's live component, answered with a string. A handle is
/// written by its asset path, as Bevy's scene files have it.
pub const TO_RON_METHOD: &str = "oxeon.to_ron";

/// The method that translates a value from a scene file's RON to
/// `world.get`'s JSON: `{ type_path, ron }`. A handle is answered as its
/// reference, `{ "Path": "ship.png" }`.
pub const FROM_RON_METHOD: &str = "oxeon.from_ron";

/// The method that despawns an entity unless entities are linked to it:
/// `{ entity }` (bits). Bevy's despawn takes along every entity of a
/// relationship whose target despawns its sources (`linked_spawn`:
/// `Children`, and any of the game's own, reflected or not), so an entity
/// with such a relationship target is refused with [`LINKED_CODE`], nothing
/// despawned. Checked and despawned in one exclusive system: no frame of
/// the game's comes between them.
pub const DESPAWN_UNLINKED_METHOD: &str = "oxeon.despawn_unlinked";

/// The methods that only read a game: the ones a read-only game serves,
/// and a plugin with the editor's `read` grant (not `edit`) may call. A list
/// of what is allowed, so a method a later Bevy adds is refused until it is
/// known to only read.
pub const READING_METHODS: &[&str] = &[
    HELLO_METHOD,
    TIMING_METHOD,
    // Translations: they read the type registry, a component, and the
    // asset server's handles (starting no load).
    TO_RON_METHOD,
    FROM_RON_METHOD,
    "rpc.discover",
    "registry.schema",
    "world.query",
    "world.get_components",
    "world.list_components",
    "world.get_resources",
    "world.list_resources",
];

/// The JSON-RPC error code of a request naming a type the game hides.
pub const HIDDEN_CODE: i16 = -23901;

/// The JSON-RPC error code of a request a read-only game refuses.
pub const READ_ONLY_CODE: i16 = -23902;

/// The JSON-RPC error code of [`DESPAWN_UNLINKED_METHOD`] refusing an
/// entity other entities are linked to.
pub const LINKED_CODE: i16 = -23903;

/// The JSON-RPC error code of a change in place (`world.mutate_components`,
/// `world.mutate_resources`) of an immutable component or resource, which
/// Bevy's reflection would panic on (`ChildOf` in Bevy 0.20).
pub const IMMUTABLE_CODE: i16 = -23904;

/// The type path of the companion's `StableId` component (scene files keep
/// it, so the companion's crate keeps its name for every Bevy version).
pub const STABLE_ID_TYPE_PATH: &str = "oxeon_editor_companion::StableId";

/// The type path of the companion's `Internal` marker, on Bevy's observers
/// and registered systems: `world.entities` leaves out what has it.
pub const INTERNAL_TYPE_PATH: &str = "oxeon_editor_companion::Internal";

/// The largest request body the companion reads.
pub const MAX_REQUEST: usize = 1 << 20;

/// `oxeon.hello`'s answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hello {
    /// [`PROTOCOL`] of the companion.
    pub protocol: u32,
    /// The game's Bevy version, major and minor (`0.20`).
    pub bevy: String,
    /// Whether the game refuses every request that would change it.
    #[serde(default)]
    pub read_only: bool,
}

/// `oxeon.timing`'s answer: the game's time per frame, in microseconds
/// (`docs/editor/API.md`, "The game's time per frame").
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Timing {
    /// The frames measured.
    pub frames: u64,
    /// The last whole frame's wall-clock time.
    pub frame_us: u64,
    /// The part of it BRP's schedule took.
    pub remote_us: u64,
    /// Every measured frame's time, added up.
    pub frame_total_us: u64,
    /// Every measured frame's BRP time, added up.
    pub remote_total_us: u64,
}
