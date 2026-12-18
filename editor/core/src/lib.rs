//! The Oxeon editor's core, headless: sessions with games, the command line
//! and its commands, and reading a game's world. `docs/editor/API.md` is
//! its spec (API level 0); `docs/EDITOR.md` the design.
//!
//! ```no_run
//! let mut editor = oxeon_editor::Editor::new();
//! editor.run_line(":attach 127.0.0.1:15702 the-token").unwrap();
//! println!("{}", editor.run_line(":get #player").unwrap());
//! ```

mod api;
mod bevy;
mod brp;
pub mod events;
mod grants;
mod install;
mod line;
pub mod machine;
mod ports;
mod scene;
mod selection;
mod theme;
mod ui;

use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub use api::*;
use brp::{BrpFailure, Client};
pub use events::Event;
pub use grants::{EditorGrant, Plugin};
pub use install::{
    Asks, GrantAsked, Installed, MAX_PLUGIN_BYTES, MAX_PLUGIN_DEPTH, MAX_PLUGIN_ENTRIES,
    MAX_PLUGIN_FILE_BYTES, MIN_API_LEVEL, MachineAsked, PLUGINS_LOCK, PluginPackage, digest,
};
pub use line::{hidden, printable};
pub use machine::{Access, AccessDir, Machine, MachineGrant};
/// `session.timing`'s answer.
pub use oxeon_editor_protocol::Timing;
use oxeon_editor_protocol::{
    DESPAWN_UNLINKED_METHOD, FROM_RON_METHOD, HELLO_METHOD, HIDDEN_CODE, Hello, IMMUTABLE_CODE,
    LINKED_CODE, MAX_TOKEN_LEN, PROTOCOL, READ_ONLY_CODE, READING_METHODS, STABLE_ID_TYPE_PATH,
    TIMING_METHOD, TO_RON_METHOD,
};
pub use ports::{Ports, SessionPort};
use scene::Scene;
pub use selection::{MAX_SELECTION, Selection};
use serde_json::{Value, json};
pub use theme::{
    CONTRAST_PAIRS, DEFAULT_THEME, MAX_THEME_NAME, MAX_THEMES, MIN_CONTRAST, Theme, Tokens,
    contrast, luminance, parse_color,
};
pub use ui::{
    Dock, Entities as UiEntities, MAX_PANEL_NAME, MAX_PANELS, MAX_TITLE, Panel, UiChange,
};

/// A command's code: the editor, and one JSON value per argument typed.
pub type Handler = Box<HandlerFn>;

type HandlerFn = dyn Fn(&mut Editor, Vec<Value>) -> Result<Value, ApiError> + Send + Sync;

struct Command {
    spec: CommandSpec,
    handler: Arc<HandlerFn>,
    /// The grants a plugin needs to run it, checked before it runs (its
    /// code is checked again where it takes effect).
    needs: &'static [EditorGrant],
    /// Whether it writes to a game or changes the sessions (one of the
    /// core's: `core_writes`): refused to a plugin while events are
    /// delivered (`in_event`) before it reads anything.
    writes: bool,
    /// The namespace of the plugin that registered it (one plugin per
    /// namespace: `install.rs`); `None` for the core's, and those
    /// registered from Rust.
    owner: Option<String>,
}

/// Runs plugins' code, for their commands: the editor's app gives it
/// ([`Editor::set_plugin_code`]), as the core has no runtime.
pub trait PluginCode: Send + Sync {
    /// Whether `plugin` has the function `function`, taking nothing and
    /// returning nothing, to run as a command's handler.
    fn has(&self, plugin: &str, function: &str) -> bool;

    /// Runs `plugin`'s `function` with `editor` answering its calls, each
    /// made with [`Editor::call_as`] as `plugin`. `Err` if it failed
    /// (panicked, ran out of fuel or time) or couldn't run.
    fn run(&self, editor: &mut Editor, plugin: &Plugin, function: &str) -> Result<(), ApiError>;
}

/// The most commands a plugin may register.
pub const MAX_COMMANDS_PER_PLUGIN: usize = 256;

/// The most rows `world.entities` gives; past it, `truncated` counts the
/// rest (about 1 MiB of JSON, a quarter of what a plugin's call may take).
pub const MAX_ENTITY_ROWS: usize = 10_000;

/// The most bytes a plugin's command's spec may take, as JSON.
pub const MAX_COMMAND_SPEC: usize = 4096;

/// The most bytes a plugin's command's arguments, and its reply, may take
/// each, as JSON.
pub const MAX_COMMAND_VALUE: usize = 1 << 20;

/// How many plugins' commands may run one inside another (a command run by
/// a command's handler): each holds a plugin's code, and its stack, on the
/// thread that runs them.
pub const MAX_COMMAND_DEPTH: usize = 2;

/// A plugin's command that runs: its arguments, and what it replied.
struct Running {
    plugin: String,
    args: Vec<Value>,
    reply: Option<Result<Value, ApiError>>,
}

struct Attached {
    session: Session,
    client: Client,
    /// Its port, which no plugin listens on while it's attached.
    _port: SessionPort,
}

/// The editor: its sessions and its commands.
pub struct Editor {
    /// Oldest first.
    sessions: Vec<Attached>,
    next_session: SessionId,
    commands: BTreeMap<String, Command>,
    /// The edit log, oldest first.
    log: Vec<LogEntry>,
    replay: Option<Replaying>,
    /// The plugins making the call that runs, outermost first: it may do
    /// what every one of them was granted. None: the user's call, which may
    /// do everything.
    callers: Vec<Plugin>,
    /// How long one of the user's commands or calls may wait for games in
    /// all ([`Editor::set_command_time`]).
    command_time: Duration,
    /// When the user's command or call that runs must have its answers.
    deadline: Option<Instant>,
    /// The plugins' commands that run, outermost first.
    running: Vec<Running>,
    /// What runs plugins' code, for their commands. None: plugins can't
    /// register commands.
    code: Option<Arc<dyn PluginCode>>,
    /// The configuration folder: `Plugins.lock` and the plugins' git
    /// cache. None: plugins can't be installed.
    config: Option<PathBuf>,
    /// The events queued for the app to trigger ([`Editor::take_events`]).
    events: events::Queue,
    /// Whether the app is delivering events to plugins' observers
    /// ([`Editor::set_delivering`]): their calls that would make events are
    /// refused (`in_event`).
    delivering: bool,
    /// The panels, and what changed in them for the app to make.
    ui: ui::Ui,
    /// The themes, and the current one.
    themes: theme::Themes,
    /// The entities the user works on (`selection.get`).
    selection: Selection,
    /// The plugins uninstalled since the app last took them
    /// ([`Editor::take_uninstalled`]), to take out of its world.
    uninstalled: Vec<String>,
    /// The ports its sessions and its plugins' listeners hold
    /// ([`Editor::ports`]).
    ports: Arc<Ports>,
}

/// A replay of the edit log: `edits[..at]` are applied, the rest reverted.
struct Replaying {
    session: SessionId,
    edits: Vec<u32>,
    at: usize,
    skipped: Vec<Skipped>,
}

/// The errors of one edit that leave it out of a replay rather than stop
/// it: the edit can't be made in this game, but the next one may be.
const SKIPPABLE: [&str; 7] = [
    "no_entity",
    "ambiguous_id",
    "no_component",
    "no_resource",
    "no_field",
    "hidden",
    "game_error",
];

impl Default for Editor {
    fn default() -> Self {
        Editor::new()
    }
}

impl Editor {
    /// An editor with the core's commands and no session.
    pub fn new() -> Editor {
        let mut editor = Editor {
            sessions: Vec::new(),
            next_session: 1,
            commands: BTreeMap::new(),
            log: Vec::new(),
            replay: None,
            callers: Vec::new(),
            command_time: brp::TIMEOUT,
            deadline: None,
            running: Vec::new(),
            code: None,
            config: None,
            events: events::Queue::default(),
            delivering: false,
            ui: ui::Ui::default(),
            themes: theme::Themes::default(),
            selection: Selection::default(),
            uninstalled: Vec::new(),
            ports: Arc::default(),
        };
        core_commands(&mut editor);
        editor
    }

    /// An editor whose configuration folder is `config`: its installed
    /// plugins are recorded there, in `Plugins.lock`.
    pub fn with_config(config: impl Into<PathBuf>) -> Editor {
        Editor {
            config: Some(config.into()),
            ..Editor::new()
        }
    }

    /// The configuration folder (`--config`, by default
    /// `$OXEON_HOME/editor`): `Plugins.lock`, the git cache, and the
    /// app's `docks.toml`. None: nothing is installed or saved.
    pub fn config_folder(&self) -> Option<&Path> {
        self.config.as_deref()
    }

    /// The ports its sessions and its plugins' listeners hold, which the
    /// app shares with its plugins' runtime: a plugin never listens on a
    /// session's port, and `session.attach` refuses a plugin's
    /// (`plugin_port`).
    pub fn ports(&self) -> Arc<Ports> {
        self.ports.clone()
    }

    // Sessions

    /// `session.attach`: attaches to the game whose companion listens on
    /// `address`, with its token.
    pub fn attach(&mut self, address: &str, token: &str) -> Result<Session, ApiError> {
        self.need(EditorGrant::Sessions, "`session.attach`")?;
        self.not_in_event("`session.attach`")?;
        // Before connecting: the token goes into the request's header as it
        // is, and a line break in it would let a caller (a plugin with only
        // `sessions`) write its own request to any local port.
        if !oxeon_editor_protocol::is_token(token) {
            return Err(ApiError::new(
                "bad_argument",
                format!(
                    "a token is 1 to {MAX_TOKEN_LEN} printable ASCII characters, without spaces"
                ),
            ));
        }
        let addr = loopback(address)?;
        // Held from now: no plugin starts listening on the port while the
        // editor connects, and none listening there is sent the token.
        let port = self.ports.hold_session(addr.port()).ok_or_else(|| {
            ApiError::new(
                "plugin_port",
                format!(
                    "{addr}: a plugin listens on port {}, so it isn't attached to (the token would go to the plugin)",
                    addr.port()
                ),
            )
        })?;
        let client = Client::new(addr, token.to_owned());
        // What a server that isn't the companion answers stays out of the
        // error: the caller may be a plugin, which mustn't read other local
        // services through it. The codes and the OS's error remain, for the
        // user to find the right port.
        let not_companion = || {
            ApiError::new(
                "incompatible",
                format!("{addr} isn't a game with the Oxeon editor's companion"),
            )
        };
        let hello = client
            .call(HELLO_METHOD, Value::Null, self.brp_timeout())
            .map_err(|f| match f {
                BrpFailure::Refused => ApiError::new("refused", REFUSED_REQUEST),
                BrpFailure::Unsigned(401) => ApiError::new("refused", REFUSED),
                BrpFailure::NotTheGame => not_the_game(&addr),
                BrpFailure::BadToken => ApiError::new("bad_argument", "not a token"),
                BrpFailure::Unreachable(e) => ApiError::new("unreachable", format!("{addr}: {e}")),
                BrpFailure::TimedOut(t) => {
                    ApiError::new("unreachable", format!("{addr}: no answer within {t:?}"))
                }
                // The companion answers 403 to a request whose `Host` isn't
                // its own address: another server, or the wrong port.
                BrpFailure::Unsigned(403) => ApiError::new(
                    "incompatible",
                    format!(
                        "{addr} refused the request (HTTP 403): the address may not be the companion's; check the game's port"
                    ),
                ),
                BrpFailure::Unsigned(_) | BrpFailure::Http(_) | BrpFailure::Rpc { .. } => {
                    not_companion()
                }
            })?;
        let hello: Hello = serde_json::from_value(hello).map_err(|_| not_companion())?;
        if hello.protocol != PROTOCOL || !bevy::SUPPORTED.contains(&hello.bevy.as_str()) {
            // A version as the companion gives one (`0.20`), or none.
            let bevy = if hello.bevy.len() <= 8
                && hello.bevy.bytes().all(|b| b.is_ascii_digit() || b == b'.')
            {
                hello.bevy.as_str()
            } else {
                "an unknown version"
            };
            return Err(ApiError::new(
                "incompatible",
                format!(
                    "the game's companion speaks protocol {} with Bevy {bevy}; this editor, protocol {PROTOCOL} with Bevy {}",
                    hello.protocol,
                    bevy::SUPPORTED.join(", ")
                ),
            ));
        }
        let session = Session {
            id: self.next_session,
            address: addr.to_string(),
            bevy: hello.bevy,
            read_only: hello.read_only,
            state: SessionState::Attached,
            scene: None,
        };
        self.next_session += 1;
        self.sessions.push(Attached {
            session: session.clone(),
            client,
            _port: port,
        });
        self.events.push(Event::SessionAttached {
            session: session.id,
        });
        Ok(session)
    }

    /// `session.detach`: the game keeps running, unchanged.
    pub fn detach(&mut self, session: SessionId) -> Result<(), ApiError> {
        self.need(EditorGrant::Sessions, "`session.detach`")?;
        self.not_in_event("`session.detach`")?;
        let index = self.index(session)?;
        self.sessions.remove(index);
        self.events.push(Event::SessionDetached { session });
        self.unselect_session(session);
        Ok(())
    }

    /// `session.scene`: names the game's scene file, where kept edits go.
    pub fn set_scene(&mut self, session: SessionId, path: &str) -> Result<Session, ApiError> {
        self.need(EditorGrant::Scene, "`session.scene`")?;
        // Only a scene file is read and rewritten: not any file the
        // editor's user can write.
        if !scene::is_scene_name(path) {
            return Err(ApiError::new(
                "bad_argument",
                format!("`{path}` isn't a scene file: its name ends in `.scn.ron` or `.scn`"),
            ));
        }
        let index = self.index(session)?;
        let session = &mut self.sessions[index].session;
        session.scene = Some(path.to_owned());
        Ok(session.clone())
    }

    /// `session.list`, oldest first.
    pub fn sessions(&self) -> Vec<Session> {
        self.sessions.iter().map(|s| s.session.clone()).collect()
    }

    fn index(&self, session: SessionId) -> Result<usize, ApiError> {
        self.sessions
            .iter()
            .position(|s| s.session.id == session)
            .ok_or_else(|| ApiError::new("no_session", format!("no session {session}")))
    }

    /// The command line's session: the one attached last and not detached.
    fn current(&self) -> Result<SessionId, ApiError> {
        self.sessions
            .last()
            .map(|s| s.session.id)
            .ok_or_else(|| ApiError::new("no_session", "not attached to a game"))
    }

    /// How long a game's answer may take: shorter for a plugin's call,
    /// which holds the editor's frame; for the user's, what is left of the
    /// command's time ([`Editor::set_command_time`]), however many
    /// requests it makes.
    fn brp_timeout(&self) -> Duration {
        if !self.callers.is_empty() {
            return brp::PLUGIN_TIMEOUT;
        }
        match self.deadline {
            Some(deadline) => deadline
                .saturating_duration_since(Instant::now())
                .min(brp::TIMEOUT),
            None => brp::TIMEOUT,
        }
    }

    /// How long one of the user's commands (`run_line`) or calls (`call`)
    /// may wait for games in all, its requests together: by default
    /// [`brp::TIMEOUT`], 10 s. Past it the request waiting fails and its
    /// session is `lost`, as when a game doesn't answer one request, so a
    /// slow game holds the window's frame that long at most per command.
    pub fn set_command_time(&mut self, time: Duration) {
        self.command_time = time;
    }

    /// Runs `f` as the user's command, its requests to games within
    /// [`Editor::set_command_time`] together; a plugin's call, or one
    /// inside a command already timed, as it is.
    fn timed<T>(&mut self, f: impl FnOnce(&mut Editor) -> T) -> T {
        /// Ends the deadline with the command, even by a panic.
        struct Timed<'a>(&'a mut Editor);
        impl Drop for Timed<'_> {
            fn drop(&mut self) {
                self.0.deadline = None;
            }
        }
        if !self.callers.is_empty() || self.deadline.is_some() {
            return f(self);
        }
        self.deadline = Some(Instant::now() + self.command_time);
        let timed = Timed(self);
        f(&mut *timed.0)
    }

    /// Calls a BRP method on a session's game. A game that doesn't answer
    /// makes the session `lost`.
    fn brp(&mut self, index: usize, method: &str, params: Value) -> Result<Value, ApiError> {
        // Every request to a game comes here: a plugin's needs its grant,
        // whichever call or command makes it.
        let grant = if READING_METHODS.contains(&method) {
            EditorGrant::Read
        } else {
            EditorGrant::Edit
        };
        self.need(grant, &format!("the game's `{method}`"))?;
        if grant == EditorGrant::Edit {
            self.not_in_event(&format!("the game's `{method}`"))?;
        }
        let timeout = self.brp_timeout();
        let plugins = !self.callers.is_empty();
        let attached = &mut self.sessions[index];
        if attached.session.state == SessionState::Lost {
            return Err(lost(&attached.session));
        }
        let answer = if timeout.is_zero() {
            // The user's command has used its time: as if this one
            // weren't answered.
            Err(BrpFailure::TimedOut(timeout))
        } else {
            attached.client.call(method, params, timeout)
        };
        answer.map_err(|f| match f {
            // A plugin's call waits less than the user's: the game may
            // only be slow, so its session stays.
            BrpFailure::TimedOut(t) if plugins => ApiError::new(
                "timed_out",
                format!("the game didn't answer a plugin's call within {t:?}"),
            ),
            BrpFailure::Unreachable(_) | BrpFailure::TimedOut(_) => {
                // (A lost session refuses every request first: this
                // happens once per session.)
                attached.session.state = SessionState::Lost;
                self.events.push(Event::SessionLost {
                    session: attached.session.id,
                });
                lost(&attached.session)
            }
            BrpFailure::Refused => ApiError::new("refused", REFUSED_REQUEST),
            BrpFailure::BadToken => ApiError::new("refused", REFUSED),
            // The game is gone and another program answers on its
            // port: the session is lost, as when nothing answers. Any
            // unsigned answer, a refusal too: the game, which took
            // the token, signs every answer to a signed request.
            BrpFailure::NotTheGame | BrpFailure::Unsigned(_) => {
                attached.session.state = SessionState::Lost;
                self.events.push(Event::SessionLost {
                    session: attached.session.id,
                });
                not_the_game(&attached.session.address)
            }
            BrpFailure::Rpc { code, message } if code == bevy::ENTITY_NOT_FOUND => {
                ApiError::new("no_entity", message)
            }
            BrpFailure::Rpc { code, message } if bevy::RESOURCE_ERRORS.contains(&code) => {
                ApiError::new("no_resource", message)
            }
            BrpFailure::Rpc { code, message } if code == i64::from(HIDDEN_CODE) => {
                ApiError::new("hidden", message)
            }
            BrpFailure::Rpc { code, message } if code == i64::from(READ_ONLY_CODE) => {
                ApiError::new("read_only", message)
            }
            BrpFailure::Rpc { code, message } if code == i64::from(LINKED_CODE) => {
                ApiError::new("has_children", message)
            }
            // The companion names the type, which a plugin may read:
            // escaped as every game text shown is.
            BrpFailure::Rpc { code, message } if code == i64::from(IMMUTABLE_CODE) => {
                ApiError::new("bad_argument", printable(&message))
            }
            BrpFailure::Http(message) | BrpFailure::Rpc { message, .. } => {
                ApiError::new("game_error", format!("{method}: {message}"))
            }
        })
    }

    /// `session.timing`: the game's time per frame.
    pub fn timing(&mut self, session: SessionId) -> Result<Timing, ApiError> {
        let index = self.index(session)?;
        let timing = self.brp(index, TIMING_METHOD, Value::Null)?;
        serde_json::from_value(timing)
            .map_err(|e| ApiError::new("game_error", format!("{TIMING_METHOD}: {e}")))
    }

    // Reading the world

    /// `world.get`: an entity's components, all of them or the ones named
    /// by full type path.
    pub fn get(
        &mut self,
        session: SessionId,
        entity: &EntityRef,
        components: Option<Vec<String>>,
    ) -> Result<EntityData, ApiError> {
        let index = self.index(session)?;
        let bits = self.resolve(index, entity)?;
        self.read(index, entity, bits, components)
    }

    /// `world.get_resource`: a resource, by full type path.
    pub fn get_resource(
        &mut self,
        session: SessionId,
        resource: &str,
    ) -> Result<ResourceData, ApiError> {
        let index = self.index(session)?;
        self.resource(index, resource)
    }

    fn resource(&mut self, index: usize, resource: &str) -> Result<ResourceData, ApiError> {
        let mut read = self.brp(
            index,
            "world.get_resources",
            json!({ "resource": resource }),
        )?;
        Ok(ResourceData {
            resource: resource.to_owned(),
            value: read["value"].take(),
        })
    }

    /// The type paths of the game's resources.
    fn resource_paths(&mut self, index: usize) -> Result<Vec<String>, ApiError> {
        let list = self.brp(index, "world.list_resources", Value::Null)?;
        Ok(serde_json::from_value(list).unwrap_or_default())
    }

    /// An entity's bits, finding a stable id among the game's entities.
    fn resolve(&mut self, index: usize, entity: &EntityRef) -> Result<u64, ApiError> {
        let id = match entity {
            EntityRef::Entity { entity } => return Ok(*entity),
            EntityRef::Id { id } => id,
        };
        let params = json!({
            "data": { "components": [STABLE_ID_TYPE_PATH] },
            "filter": { "with": [STABLE_ID_TYPE_PATH] },
        });
        let rows = self.brp(index, "world.query", params)?;
        let found: Vec<u64> = rows
            .as_array()
            .into_iter()
            .flatten()
            .filter(|row| stable_id(&row["components"][STABLE_ID_TYPE_PATH]) == Some(id))
            .filter_map(|row| row["entity"].as_u64())
            .collect();
        match found[..] {
            [] => Err(ApiError::new(
                "no_entity",
                format!("no entity has the stable id `{id}`"),
            )),
            [bits] => Ok(bits),
            _ => Err(ApiError::new(
                "ambiguous_id",
                format!(
                    "entities {} all have the stable id `{id}`",
                    found
                        .iter()
                        .map(|&b| bevy::display(b))
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            )),
        }
    }

    /// `world.entities`: every entity of the game, with its stable id,
    /// `Name` and parent, by index, the first [`MAX_ENTITY_ROWS`] of them.
    /// A type the game hides is left out of every row.
    pub fn entities(&mut self, session: SessionId) -> Result<Entities, ApiError> {
        let index = self.index(session)?;
        let paths = [STABLE_ID_TYPE_PATH, bevy::NAME, bevy::CHILD_OF];
        let mut filter = 0;
        let rows = match self.query_entities(index, &paths, &mut filter) {
            Ok(rows) => rows,
            // The companion refuses a query naming a hidden type, and
            // doesn't say which: each alone, leaving out the hidden ones.
            Err(error) if error.code == "hidden" => {
                let mut rows = self.query_entities(index, &[], &mut filter)?;
                let mut at: BTreeMap<u64, usize> = BTreeMap::new();
                for (i, row) in rows.as_array().into_iter().flatten().enumerate() {
                    if let Some(bits) = row["entity"].as_u64() {
                        at.insert(bits, i);
                    }
                }
                for path in paths {
                    let some = match self.query_entities(index, &[path], &mut filter) {
                        Ok(some) => some,
                        Err(error) if error.code == "hidden" => continue,
                        Err(error) => return Err(error),
                    };
                    for row in some.as_array().into_iter().flatten() {
                        let (Some(bits), Some(value)) =
                            (row["entity"].as_u64(), row["components"].get(path))
                        else {
                            continue;
                        };
                        if let Some(&i) = at.get(&bits) {
                            rows[i]["components"][path] = value.clone();
                        }
                    }
                }
                rows
            }
            Err(error) => return Err(error),
        };
        let mut list: Vec<EntityRow> = rows
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|row| {
                let components = &row["components"];
                let entity = row["entity"].as_u64()?;
                Some(EntityRow {
                    entity,
                    display: bevy::display(entity),
                    id: stable_id(&components[STABLE_ID_TYPE_PATH]).map(str::to_owned),
                    name: name(&components[bevy::NAME]),
                    parent: parent(&components[bevy::CHILD_OF]),
                })
            })
            .collect();
        list.sort_by_key(|row| bevy::order(row.entity));
        let truncated = list.len().saturating_sub(MAX_ENTITY_ROWS) as u64;
        list.truncate(MAX_ENTITY_ROWS);
        Ok(Entities {
            rows: list,
            truncated,
        })
    }

    /// `world.query` for every entity, with `paths` if it has them
    /// (`option`) and without Bevy's own entities, by the filter
    /// `bevy::FILTERS[filter]`. A game whose BRP refuses the filter (one
    /// that takes a type it doesn't register as an error) is asked again
    /// with the next, and `filter` stays there for the call's later
    /// queries.
    fn query_entities(
        &mut self,
        index: usize,
        paths: &[&str],
        filter: &mut usize,
    ) -> Result<Value, ApiError> {
        loop {
            let without = bevy::FILTERS[*filter];
            let mut query = json!({ "data": { "option": paths } });
            if !without.is_empty() {
                query["filter"] = json!({ "without": without });
            }
            match self.brp(index, "world.query", query) {
                Err(error) if error.code == "game_error" && *filter + 1 < bevy::FILTERS.len() => {
                    *filter += 1
                }
                answer => return answer,
            }
        }
    }

    /// The type paths of an entity's components.
    fn component_paths(&mut self, index: usize, bits: u64) -> Result<Vec<String>, ApiError> {
        let list = self.brp(index, "world.list_components", json!({ "entity": bits }))?;
        Ok(serde_json::from_value(list).unwrap_or_default())
    }

    fn read(
        &mut self,
        index: usize,
        entity: &EntityRef,
        bits: u64,
        components: Option<Vec<String>>,
    ) -> Result<EntityData, ApiError> {
        let components = match components {
            Some(components) => components,
            None => self.component_paths(index, bits)?,
        };
        let params = json!({ "entity": bits, "components": components, "strict": false });
        let mut read = self.brp(index, "world.get_components", params)?;
        let components = match read["components"].take() {
            Value::Object(map) => map,
            _ => Default::default(),
        };
        let mut components = components;
        let mut skipped: serde_json::Map<String, Value> = match read["errors"].take() {
            Value::Object(map) => map
                .into_iter()
                .map(|(path, error)| {
                    let reason = error["message"].as_str().map(str::to_owned);
                    (
                        path,
                        Value::String(reason.unwrap_or_else(|| error.to_string())),
                    )
                })
                .collect(),
            _ => Default::default(),
        };
        // What BRP's JSON can't hold (a handle), the game translates with
        // its scene files' rules: a handle as its asset path.
        for (path, reason) in &mut skipped {
            let read = self
                .brp(
                    index,
                    TO_RON_METHOD,
                    json!({ "type_path": path, "entity": bits }),
                )
                .and_then(|ron| {
                    self.brp(
                        index,
                        FROM_RON_METHOD,
                        json!({ "type_path": path, "ron": ron }),
                    )
                });
            match read {
                Ok(value) => {
                    components.insert(path.clone(), value);
                }
                Err(error) if error.code == "game_error" => {
                    let message = error.message;
                    *reason = Value::String(match message.split_once(": ") {
                        Some((method, rest)) if method == TO_RON_METHOD => rest.to_owned(),
                        _ => message,
                    });
                }
                Err(error) => return Err(error),
            }
        }
        skipped.retain(|path, _| !components.contains_key(path));
        let id = stable_id(
            &components
                .get(STABLE_ID_TYPE_PATH)
                .cloned()
                .unwrap_or_default(),
        )
        .map(str::to_owned)
        .or(match entity {
            EntityRef::Id { id } => Some(id.clone()),
            EntityRef::Entity { .. } => None,
        });
        Ok(EntityData {
            entity: bits,
            display: bevy::display(bits),
            id,
            components,
            skipped,
        })
    }

    // Editing the world: the edit log

    /// `world.set`: writes one component of an entity, or one field of it,
    /// and records the edit in the log. After the game's next frame the
    /// value is read back: if the game wrote over it, the entry is
    /// `overwritten`.
    pub fn set(
        &mut self,
        session: SessionId,
        entity: &EntityRef,
        component: &str,
        field: Option<&str>,
        value: Value,
    ) -> Result<LogEntry, ApiError> {
        self.not_in_event("`world.set`")?;
        let index = self.writable(session)?;
        self.not_replaying(session)?;
        let bits = self.resolve(index, entity)?;
        let (data, whole) = self.component(index, entity, bits, component)?;
        let place = Place::Component {
            bits,
            component: component.to_owned(),
        };
        self.edit(index, session, place, data.id, whole, field, value)
    }

    /// `world.set` of a resource: as [`Editor::set`].
    pub fn set_resource(
        &mut self,
        session: SessionId,
        resource: &str,
        field: Option<&str>,
        value: Value,
    ) -> Result<LogEntry, ApiError> {
        self.not_in_event("`world.set`")?;
        let index = self.writable(session)?;
        self.not_replaying(session)?;
        let whole = self.resource(index, resource)?.value;
        let place = Place::Resource(resource.to_owned());
        self.edit(index, session, place, None, whole, field, value)
    }

    /// `world.spawn`: spawns an entity with `components` (full type path
    /// to value, as `world.get` reads them) and records the spawn in the
    /// log, where reverting it despawns the entity. After the game's next
    /// frame the entity is looked for: if the game despawned it, the entry
    /// is `overwritten`.
    pub fn spawn(
        &mut self,
        session: SessionId,
        components: serde_json::Map<String, Value>,
    ) -> Result<LogEntry, ApiError> {
        self.not_in_event("`world.spawn`")?;
        let index = self.writable(session)?;
        self.not_replaying(session)?;
        spawnable(&components)?;
        let bits = self.spawn_entity(index, &components).map_err(|error| {
            // The game couldn't make the components (a type it doesn't
            // register, a value that isn't the type's): nothing spawned.
            if error.code == "game_error" {
                ApiError::new("bad_argument", printable(&error.message))
            } else {
                error
            }
        })?;
        let k = self.log.len();
        let n = k as u32 + 1;
        self.log.push(LogEntry {
            n,
            kind: EditKind::Spawn,
            session,
            entity: Some(bits),
            id: None,
            component: None,
            resource: None,
            field: None,
            old: Value::Null,
            new: Value::Object(components),
            state: EditState::Applied,
            warning: None,
            kept: false,
        });
        self.events.push(Event::EditApplied {
            n,
            kind: EditKind::Spawn,
        });
        self.check(k, index);
        Ok(self.log[k].clone())
    }

    /// Spawns an entity with `components` in a session's game: its bits.
    fn spawn_entity(
        &mut self,
        index: usize,
        components: &serde_json::Map<String, Value>,
    ) -> Result<u64, ApiError> {
        let spawned = self.brp(index, SPAWN_METHOD, json!({ "components": components }))?;
        spawned["entity"].as_u64().ok_or_else(|| {
            ApiError::new(
                "game_error",
                format!("{SPAWN_METHOD}: the answer names no entity"),
            )
        })
    }

    /// Writes `value` at `field` of `whole`, the value at `place`, and
    /// records the edit.
    #[allow(clippy::too_many_arguments)]
    fn edit(
        &mut self,
        index: usize,
        session: SessionId,
        place: Place,
        id: Option<String>,
        mut whole: Value,
        field: Option<&str>,
        value: Value,
    ) -> Result<LogEntry, ApiError> {
        let old = at(&mut whole, field)?.clone();
        // Only the edited field is written, so a field the game changes
        // meanwhile isn't undone; the whole value was read for the log.
        let paths = brp_paths(&mut whole, field)?;
        self.write(index, &place, &paths, value.clone())?;
        // Recorded once written, so that a game lost after the write still
        // has its edit in the log.
        let k = self.log.len();
        let (entity, component, resource) = match place {
            Place::Component { bits, component } => (Some(bits), Some(component), None),
            Place::Resource(resource) => (None, None, Some(resource)),
        };
        self.log.push(LogEntry {
            n: k as u32 + 1,
            kind: EditKind::Set,
            session,
            entity,
            id,
            component,
            resource,
            field: field.map(str::to_owned),
            old,
            new: value,
            state: EditState::Applied,
            warning: None,
            kept: false,
        });
        self.events.push(Event::EditApplied {
            n: k as u32 + 1,
            kind: EditKind::Set,
        });
        self.check(k, index);
        Ok(self.log[k].clone())
    }

    /// Reads an entry's value back after the game's next frame: if the game
    /// wrote over it, the entry is `overwritten`. An entity or a component
    /// the game removed since counts as overwritten too. If the check
    /// itself fails, the write stands but is unverified.
    fn check(&mut self, k: usize, index: usize) {
        let checked = match self.log[k].kind {
            // A spawn holds while the entity is there; its components are
            // the game's to change from then on.
            EditKind::Spawn => {
                let bits = self.log[k].entity.expect("a spawn has its entity");
                self.next_frame(index)
                    .and_then(|()| self.exists(index, bits))
            }
            EditKind::Set => {
                let place = Place::of(&self.log[k]);
                let field = self.log[k].field.clone();
                let field = field.as_deref();
                self.next_frame(index)
                    .and_then(|()| match self.value_at(index, &place) {
                        Ok(mut read) => {
                            Ok(at(&mut read, field).is_ok_and(|v| same(v, &self.log[k].new)))
                        }
                        Err(error) if gone(&error) => Ok(false),
                        Err(error) => Err(error),
                    })
            }
        };
        match checked {
            Ok(true) => {}
            Ok(false) => self.log[k].state = EditState::Overwritten,
            Err(error) => {
                self.log[k].state = EditState::Unverified;
                self.log[k].warning = Some(format!(
                    "written, but not checked after the game's next frame: {error}"
                ));
            }
        }
    }

    /// `log.list`, oldest first.
    pub fn log(&self) -> Vec<LogEntry> {
        self.log.clone()
    }

    /// `log.revert`: writes an applied edit's old value back, if the value
    /// is still the edit's.
    pub fn revert(&mut self, n: u32) -> Result<LogEntry, ApiError> {
        self.not_in_event("`log.revert`")?;
        let k = self.entry(n)?;
        self.not_replaying(self.log[k].session)?;
        self.revert_entry(n)
    }

    /// [`Editor::revert`], in a replay too.
    fn revert_entry(&mut self, n: u32) -> Result<LogEntry, ApiError> {
        let k = self.entry(n)?;
        let entry = self.log[k].clone();
        match entry.state {
            EditState::Applied | EditState::Unverified => {}
            EditState::Overwritten => {
                return Err(ApiError::new(
                    "overwritten",
                    format!("edit {n} was overwritten by the game: it isn't in the game to revert"),
                ));
            }
            EditState::Reverted => {
                return Err(ApiError::new(
                    "reverted",
                    format!("edit {n} is reverted already"),
                ));
            }
        }
        let spawn = entry.kind == EditKind::Spawn;
        if let Some(later) = self.log[k + 1..].iter().rev().find(|e| {
            e.state.is_live()
                && e.session == entry.session
                && e.entity == entry.entity
                // A spawn's entity: any later edit of it.
                && (spawn || (e.component == entry.component && e.resource == entry.resource))
        }) {
            return Err(ApiError::new(
                "later_edit",
                format!(
                    "edit {} changed the same {} later: revert it first",
                    later.n,
                    if spawn {
                        "entity"
                    } else if entry.resource.is_some() {
                        "resource"
                    } else {
                        "component"
                    }
                ),
            ));
        }
        let index = self.writable(entry.session)?;
        if spawn {
            return self.despawn_entry(k, index);
        }
        let place = Place::of(&entry);
        let field = entry.field.as_deref();
        let mut whole = match self.value_at(index, &place) {
            Ok(whole) => Some(whole),
            Err(error) if gone(&error) => None,
            Err(error) => return Err(error),
        };
        let still = whole
            .as_mut()
            .and_then(|w| at(w, field).ok())
            .is_some_and(|v| same(v, &entry.new));
        let Some(mut whole) = whole.filter(|_| still) else {
            self.log[k].state = EditState::Overwritten;
            return Err(ApiError::new(
                "overwritten",
                format!("the game changed the value of edit {n} since: nothing was written"),
            ));
        };
        let paths = brp_paths(&mut whole, field)?;
        self.write(index, &place, &paths, entry.old)?;
        self.log[k].state = EditState::Reverted;
        self.log[k].warning = None;
        self.events.push(Event::EditReverted {
            n,
            kind: EditKind::Set,
        });
        Ok(self.log[k].clone())
    }

    /// Reverts a spawn: despawns its entity, if the game still has it.
    fn despawn_entry(&mut self, k: usize, index: usize) -> Result<LogEntry, ApiError> {
        let n = self.log[k].n;
        let bits = self.log[k].entity.expect("a spawn has its entity");
        // The companion's despawn checks and despawns in one system: one
        // with children or other entities linked to it (a relationship
        // that despawns with it, which may be the game's) is refused.
        match self.brp(index, DESPAWN_UNLINKED_METHOD, json!({ "entity": bits })) {
            Ok(_) => {}
            Err(error) if gone(&error) => {
                self.log[k].state = EditState::Overwritten;
                return Err(ApiError::new(
                    "overwritten",
                    format!(
                        "the game despawned {}, spawned by edit {n}, since: nothing was despawned",
                        bevy::display(bits)
                    ),
                ));
            }
            Err(error) if error.code == "has_children" => {
                return Err(ApiError::new(
                    "has_children",
                    format!(
                        "{}, spawned by edit {n}, has children or other entities linked to it, \
                         which despawning it would take along: move or despawn them first; \
                         nothing was despawned",
                        bevy::display(bits)
                    ),
                ));
            }
            Err(error) => return Err(error),
        }
        self.log[k].state = EditState::Reverted;
        self.log[k].warning = None;
        self.events.push(Event::EditReverted {
            n,
            kind: EditKind::Spawn,
        });
        Ok(self.log[k].clone())
    }

    /// Whether a session's game has the entity `bits`.
    fn exists(&mut self, index: usize, bits: u64) -> Result<bool, ApiError> {
        match self.component_paths(index, bits) {
            Ok(_) => Ok(true),
            Err(error) if gone(&error) => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// `log.revert_all`: reverts every applied edit, newest first; the
    /// entries it changed. One the game changed since is marked
    /// `overwritten` and left.
    pub fn revert_all(&mut self) -> Result<Vec<LogEntry>, ApiError> {
        self.not_in_event("`log.revert_all`")?;
        if let Some(replay) = &self.replay {
            return Err(replaying(replay.session));
        }
        let applied: Vec<u32> = self
            .log
            .iter()
            .rev()
            .filter(|e| e.state.is_live())
            .map(|e| e.n)
            .collect();
        let mut changed = Vec::new();
        for n in applied {
            match self.revert(n) {
                Ok(entry) => changed.push(entry),
                Err(error) if error.code == "overwritten" => {
                    changed.push(self.log[n as usize - 1].clone())
                }
                Err(mut error) => {
                    error.data = Some(json!({ "reverted": changed }));
                    return Err(error);
                }
            }
        }
        Ok(changed)
    }

    /// `log.keep`: writes an applied edit into the scene file of its
    /// session, into the component of the entity with its stable id.
    pub fn keep(&mut self, n: u32) -> Result<LogEntry, ApiError> {
        let k = self.entry(n)?;
        let entry = self.log[k].clone();
        match entry.state {
            EditState::Applied | EditState::Unverified => {}
            EditState::Overwritten => {
                return Err(ApiError::new(
                    "overwritten",
                    format!("edit {n} was overwritten by the game: there's nothing to keep"),
                ));
            }
            EditState::Reverted => {
                return Err(ApiError::new(
                    "reverted",
                    format!("edit {n} is reverted: there's nothing to keep"),
                ));
            }
        }
        if let (EditKind::Spawn, Some(bits)) = (entry.kind, entry.entity) {
            return Err(ApiError::new(
                "no_stable_id",
                format!(
                    "edit {n} spawned {}, which has no stable id: a spawn is live only (`scene.move` writes the entity into the scene file)",
                    bevy::display(bits)
                ),
            ));
        }
        let place = Place::of(&entry);
        if let (Place::Component { bits, .. }, None) = (&place, &entry.id) {
            return Err(ApiError::new(
                "no_stable_id",
                format!(
                    "edit {n} is of {}, which has no stable id: the game's code spawns it, and nothing names it in the next run, so its edits are live only",
                    bevy::display(*bits)
                ),
            ));
        }
        let index = self.writable(entry.session)?;
        let Some(path) = self.sessions[index].session.scene.clone() else {
            return Err(no_scene(entry.session));
        };
        let path = Path::new(&path);
        let scene_error = |e: String| ApiError::new("scene_error", e);
        self.need(EditorGrant::Scene, "the scene file")?;
        let mut scene = Scene::read(path).map_err(scene_error)?;
        // The entity's number in the file; none for a resource.
        let number = match &entry.id {
            Some(id) if entry.resource.is_none() => Some(scene
                .entity_with_id(id)
                .map_err(|e| scene_error(format!("{}: {e}", path.display())))?
                .ok_or_else(|| {
                    ApiError::new(
                        "not_in_scene",
                        format!(
                            "`#{id}` isn't in the scene file {}: the game's code spawns it, so the scene can't keep its edits (it would spawn it twice); they are live only",
                            path.display()
                        ),
                    )
                })?),
            _ => None,
        };
        let type_path = place.type_path().to_owned();
        let values = match number {
            Some(number) => scene.entities.get_mut(&number).expect("found above"),
            None => &mut scene.resources,
        };
        // The file's value with the edit made in it; the game's whole value
        // if the file hasn't the component or resource.
        let mut value = match values.get(&type_path) {
            Some(text) => self.brp(
                index,
                FROM_RON_METHOD,
                json!({ "type_path": type_path, "ron": text }),
            )?,
            None => self.value_at(index, &place)?,
        };
        *at(&mut value, entry.field.as_deref())? = entry.new.clone();
        let ron = self.brp(
            index,
            TO_RON_METHOD,
            json!({ "type_path": type_path, "value": value }),
        )?;
        let ron = ron
            .as_str()
            .ok_or_else(|| ApiError::new("game_error", format!("{TO_RON_METHOD}: not a string")))?;
        let values = match number {
            Some(number) => scene.entities.get_mut(&number).expect("found above"),
            None => &mut scene.resources,
        };
        values.insert(type_path, ron.to_owned());
        scene.write(path).map_err(scene_error)?;
        self.log[k].kept = true;
        Ok(self.log[k].clone())
    }

    /// `scene.move`: writes an entity the game's code spawns into the
    /// scene file, under a stable id (`id`, or the one the code gave it),
    /// and gives the entity that id in the game too. The game's code is
    /// then to stop spawning it: the next run has it from the file.
    pub fn move_to_scene(
        &mut self,
        session: SessionId,
        entity: &EntityRef,
        id: Option<String>,
    ) -> Result<Moved, ApiError> {
        self.not_in_event("`scene.move`")?;
        let index = self.writable(session)?;
        let bits = self.resolve(index, entity)?;
        let data = self.read(index, entity, bits, None)?;
        let own = data
            .components
            .get(STABLE_ID_TYPE_PATH)
            .and_then(stable_id)
            .map(str::to_owned);
        let id = match (own.clone(), id) {
            (_, Some(id)) if id.is_empty() => {
                return Err(ApiError::new("bad_argument", "a stable id can't be empty"));
            }
            (Some(own), Some(id)) if own != id => {
                return Err(ApiError::new(
                    "bad_argument",
                    format!(
                        "{} has the stable id `{own}` from the game's code: it moves with that one",
                        bevy::display(bits)
                    ),
                ));
            }
            (Some(id), _) | (None, Some(id)) => id,
            (None, None) => {
                return Err(ApiError::new(
                    "no_stable_id",
                    format!(
                        "{} has no stable id: name one (`:move {} <id>`)",
                        bevy::display(bits),
                        bevy::display(bits)
                    ),
                ));
            }
        };
        if own.is_none() {
            // The id is to name this entity only.
            match self.resolve(index, &EntityRef::Id { id: id.clone() }) {
                Err(error) if error.code == "no_entity" => {}
                Err(error) => return Err(error),
                Ok(other) => {
                    return Err(ApiError::new(
                        "ambiguous_id",
                        format!("{} has the stable id `{id}` already", bevy::display(other)),
                    ));
                }
            }
        }
        let Some(path) = self.sessions[index].session.scene.clone() else {
            return Err(no_scene(session));
        };
        let path = Path::new(&path);
        let scene_error = |e: String| ApiError::new("scene_error", e);
        self.need(EditorGrant::Scene, "the scene file")?;
        let mut scene = Scene::read(path).map_err(scene_error)?;
        if let Some(number) = scene
            .entity_with_id(&id)
            .map_err(|e| scene_error(format!("{}: {e}", path.display())))?
        {
            return Err(ApiError::new(
                "in_scene",
                format!(
                    "the scene file {} has `#{id}` already (its entity {number})",
                    path.display()
                ),
            ));
        }
        let mut components = data.components;
        components.insert(STABLE_ID_TYPE_PATH.to_owned(), json!(id));
        let mut left = data.skipped;
        for (path, why) in LEFT_OUT {
            if let Some(reason) = left.get_mut(path) {
                *reason = json!(why);
            }
        }
        let mut written = BTreeMap::new();
        for (type_path, value) in components {
            if let Some((_, why)) = LEFT_OUT.iter().find(|(path, _)| *path == type_path) {
                left.insert(type_path, json!(why));
                continue;
            }
            let ron = self.brp(
                index,
                TO_RON_METHOD,
                json!({ "type_path": type_path, "value": value }),
            );
            match ron {
                Ok(Value::String(ron)) => {
                    written.insert(type_path, ron);
                }
                Ok(_) => {
                    return Err(ApiError::new(
                        "game_error",
                        format!("{TO_RON_METHOD}: not a string"),
                    ));
                }
                Err(error) if error.code == "game_error" => {
                    left.insert(type_path, json!(error.message));
                }
                Err(error) => return Err(error),
            }
        }
        let number = match scene.entities.keys().next_back() {
            None => 0,
            Some(last) => last.checked_add(1).ok_or_else(|| {
                scene_error(format!("{}: no entity number is free", path.display()))
            })?,
        };
        let names: Vec<String> = written.keys().cloned().collect();
        scene.entities.insert(number, written);
        scene.write(path).map_err(scene_error)?;
        if own.is_none() {
            self.brp(
                index,
                "world.insert_components",
                json!({ "entity": bits, "components": { STABLE_ID_TYPE_PATH: id } }),
            )?;
        }
        // The log's entries of the entity name it from now on: they can be
        // kept, and replayed into the next run.
        for entry in &mut self.log {
            if entry.session == session && entry.entity == Some(bits) && entry.id.is_none() {
                entry.id = Some(id.clone());
            }
        }
        Ok(Moved {
            session,
            entity: bits,
            id,
            number,
            components: names,
            left,
        })
    }

    // Replaying the edit log

    /// `log.replay`: starts a replay into a session's game. Its edits are the
    /// log's live ones, oldest first; the ones of this game are reverted
    /// first (newest first), so the replay starts from the game as built.
    /// The ones of another session (an earlier run of the game) are
    /// replayed by stable id; their own game isn't changed.
    pub fn replay(&mut self, session: SessionId) -> Result<Replay, ApiError> {
        self.not_in_event("`log.replay`")?;
        if let Some(replay) = &self.replay {
            return Err(replaying(replay.session));
        }
        self.writable(session)?;
        let mut edits = Vec::new();
        let mut skipped = Vec::new();
        for e in self.log.iter().filter(|e| e.state.is_live()) {
            // (A spawn needs no id: it makes its entity anew.)
            if let (EditKind::Set, Some(bits), None, true) =
                (e.kind, e.entity, &e.id, e.session != session)
            {
                skipped.push(Skipped {
                    n: e.n,
                    code: "no_stable_id".to_owned(),
                    message: format!(
                        "edit {} is of {} in session {}, which has no stable id: nothing names it in session {session}",
                        e.n,
                        bevy::display(bits),
                        e.session
                    ),
                });
            } else {
                edits.push(e.n);
            }
        }
        let mut reverted = Vec::new();
        for &n in edits.iter().rev() {
            if self.log[n as usize - 1].session != session {
                continue;
            }
            match self.revert_entry(n) {
                Ok(entry) => reverted.push(entry),
                Err(error) if error.code == "overwritten" => skipped.push(skip(n, error)),
                Err(mut error) => {
                    error.data = Some(json!({ "reverted": reverted }));
                    return Err(error);
                }
            }
        }
        skipped.sort_by_key(|s| s.n);
        edits.retain(|n| skipped.iter().all(|s| s.n != *n));
        self.replay = Some(Replaying {
            session,
            edits,
            at: 0,
            skipped,
        });
        Ok(self.replay_state().expect("started"))
    }

    /// `log.step`: applies the replay's next edit. One that can't be made
    /// in the game is skipped (left out, and listed with its error), and the
    /// one after it is tried.
    pub fn step(&mut self) -> Result<Replay, ApiError> {
        self.not_in_event("`log.step`")?;
        let (session, at, len) = self.replaying()?;
        if at == len {
            return Err(ApiError::new(
                "at_end",
                "every edit of the replay is applied: step back with `log.back`, or end it with `log.replay_end`",
            ));
        }
        let index = self.writable(session)?;
        loop {
            let replay = self.replay.as_ref().expect("replaying");
            let Some(&n) = replay.edits.get(replay.at) else {
                break;
            };
            let result = self.reapply(n, session, index);
            let replay = self.replay.as_mut().expect("replaying");
            match result {
                Ok(()) => {
                    replay.at += 1;
                    break;
                }
                Err(error) if SKIPPABLE.contains(&error.code.as_str()) => {
                    replay.edits.remove(replay.at);
                    replay.skipped.push(skip(n, error));
                }
                Err(error) => return Err(error),
            }
        }
        Ok(self.replay_state().expect("replaying"))
    }

    /// Writes an entry's new value into a session's game again, its entity
    /// found by stable id if the entry is of another session. The entry
    /// becomes this session's, with the value it replaced as its old one.
    fn reapply(&mut self, n: u32, session: SessionId, index: usize) -> Result<(), ApiError> {
        let k = n as usize - 1;
        let entry = self.log[k].clone();
        if entry.kind == EditKind::Spawn {
            return self.respawn(k, session, index);
        }
        let place = match Place::of(&entry) {
            Place::Component { bits, component } => {
                let reference = match &entry.id {
                    Some(id) if entry.session != session => EntityRef::Id { id: id.clone() },
                    _ => EntityRef::Entity { entity: bits },
                };
                let bits = self.resolve(index, &reference)?;
                Place::Component { bits, component }
            }
            resource => resource,
        };
        let field = entry.field.as_deref();
        let mut whole = self.value_at(index, &place)?;
        let old = at(&mut whole, field)?.clone();
        let paths = brp_paths(&mut whole, field)?;
        self.write(index, &place, &paths, entry.new)?;
        let e = &mut self.log[k];
        e.session = session;
        if let Place::Component { bits, .. } = place {
            e.entity = Some(bits);
        }
        e.old = old;
        e.state = EditState::Applied;
        e.warning = None;
        self.events.push(Event::EditApplied {
            n,
            kind: EditKind::Set,
        });
        self.check(k, index);
        Ok(())
    }

    /// Spawns a spawn's entity again, with the components it had: a new
    /// entity, which the entry names from then on, and so do the later
    /// entries of the old one in the same game.
    fn respawn(&mut self, k: usize, session: SessionId, index: usize) -> Result<(), ApiError> {
        let entry = self.log[k].clone();
        let components = match &entry.new {
            Value::Object(components) => components.clone(),
            _ => unreachable!("a spawn's `new` is its components"),
        };
        let bits = self.spawn_entity(index, &components)?;
        if entry.session == session {
            for later in &mut self.log[k + 1..] {
                if later.session == session && later.entity == entry.entity {
                    later.entity = Some(bits);
                }
            }
        }
        let e = &mut self.log[k];
        e.session = session;
        e.entity = Some(bits);
        e.state = EditState::Applied;
        e.warning = None;
        self.events.push(Event::EditApplied {
            n: entry.n,
            kind: EditKind::Spawn,
        });
        self.check(k, index);
        Ok(())
    }

    /// `log.back`: reverts the replay's current edit. One the game changed
    /// since is left out of the replay, and listed with its error.
    pub fn back(&mut self) -> Result<Replay, ApiError> {
        self.not_in_event("`log.back`")?;
        let (_, at, _) = self.replaying()?;
        if at == 0 {
            return Err(ApiError::new(
                "at_start",
                "no edit of the replay is applied: the game is as built",
            ));
        }
        let n = self.replay.as_ref().expect("replaying").edits[at - 1];
        let result = self.revert_entry(n);
        let replay = self.replay.as_mut().expect("replaying");
        match result {
            Ok(_) => replay.at -= 1,
            Err(error) if error.code == "overwritten" => {
                replay.at -= 1;
                replay.edits.remove(replay.at);
                replay.skipped.push(skip(n, error));
            }
            Err(error) => return Err(error),
        }
        Ok(self.replay_state().expect("replaying"))
    }

    /// `log.replay_state`: the replay, if one runs.
    pub fn replay_state(&self) -> Option<Replay> {
        let replay = self.replay.as_ref()?;
        Some(Replay {
            session: replay.session,
            edits: replay.edits.clone(),
            at: replay.at as u32,
            current: replay
                .at
                .checked_sub(1)
                .map(|i| self.log[replay.edits[i] as usize - 1].clone()),
            skipped: replay.skipped.clone(),
        })
    }

    /// `log.replay_end`: ends the replay, leaving the game as it is.
    pub fn replay_end(&mut self) -> Result<Replay, ApiError> {
        self.replaying()?;
        let state = self.replay_state().expect("replaying");
        self.replay = None;
        Ok(state)
    }

    /// The replay's session, `at` and number of edits.
    fn replaying(&self) -> Result<(SessionId, usize, usize), ApiError> {
        let replay = self.replay.as_ref().ok_or_else(|| {
            ApiError::new(
                "no_replay",
                "no replay of the edit log runs: start one with `log.replay`",
            )
        })?;
        Ok((replay.session, replay.at, replay.edits.len()))
    }

    /// Refuses a change to a session's game while a replay runs in it.
    fn not_replaying(&self, session: SessionId) -> Result<(), ApiError> {
        match &self.replay {
            Some(replay) if replay.session == session => Err(replaying(session)),
            _ => Ok(()),
        }
    }

    /// An entry's index in the log.
    fn entry(&self, n: u32) -> Result<usize, ApiError> {
        (n as usize)
            .checked_sub(1)
            .filter(|&k| k < self.log.len())
            .ok_or_else(|| ApiError::new("no_edit", format!("no edit {n}")))
    }

    /// A session's index, if the game may be changed.
    fn writable(&self, session: SessionId) -> Result<usize, ApiError> {
        let index = self.index(session)?;
        let session = &self.sessions[index].session;
        if session.read_only {
            return Err(ApiError::new(
                "read_only",
                format!(
                    "session {} is read-only: the game allows no edits",
                    session.id
                ),
            ));
        }
        Ok(index)
    }

    /// One component of an entity: the entity's data, and the value.
    fn component(
        &mut self,
        index: usize,
        entity: &EntityRef,
        bits: u64,
        component: &str,
    ) -> Result<(EntityData, Value), ApiError> {
        // The stable id too, for the log's entries.
        let mut paths = vec![component.to_owned()];
        if component != STABLE_ID_TYPE_PATH {
            paths.push(STABLE_ID_TYPE_PATH.to_owned());
        }
        let mut data = self.read(index, entity, bits, Some(paths))?;
        match data.components.remove(component) {
            Some(value) => Ok((data, value)),
            None => {
                let reason = data.skipped.get(component).and_then(Value::as_str);
                Err(ApiError::new(
                    "no_component",
                    format!(
                        "{} has no component `{component}` the editor can read{}",
                        bevy::display(bits),
                        reason.map(|r| format!(": {r}")).unwrap_or_default()
                    ),
                ))
            }
        }
    }

    /// The whole value at a place: a component of an entity, or a resource.
    fn value_at(&mut self, index: usize, place: &Place) -> Result<Value, ApiError> {
        match place {
            Place::Component { bits, component } => {
                let reference = EntityRef::Entity { entity: *bits };
                Ok(self.component(index, &reference, *bits, component)?.1)
            }
            Place::Resource(resource) => Ok(self.resource(index, resource)?.value),
        }
    }

    /// Writes a value at a reflect path of a component or a resource (BRP's
    /// mutation: the value is changed in place, not removed and inserted).
    /// The first of `paths` the game accepts is used.
    fn write(
        &mut self,
        index: usize,
        place: &Place,
        paths: &[String],
        value: Value,
    ) -> Result<(), ApiError> {
        let mut first = None;
        for path in paths {
            let (method, params) = match place {
                Place::Component { bits, component } => (
                    "world.mutate_components",
                    json!({ "entity": bits, "component": component, "path": path, "value": value }),
                ),
                Place::Resource(resource) => (
                    "world.mutate_resources",
                    json!({ "resource": resource, "path": path, "value": value }),
                ),
            };
            match self.brp(index, method, params) {
                Ok(_) => return Ok(()),
                Err(error) if error.code == "game_error" => {
                    first.get_or_insert(error);
                }
                Err(error) => return Err(error),
            }
        }
        Err(first.expect("a write has a path"))
    }

    /// Waits until the game has run a whole frame after this call.
    fn next_frame(&mut self, index: usize) -> Result<(), ApiError> {
        let frames = |editor: &mut Editor| -> Result<u64, ApiError> {
            let timing = editor.brp(index, TIMING_METHOD, Value::Null)?;
            Ok(timing["frames"].as_u64().unwrap_or(0))
        };
        let start = frames(self)?;
        // Each request is answered between two frames, so this takes one
        // or two.
        for _ in 0..100 {
            if frames(self)? > start {
                return Ok(());
            }
        }
        Err(ApiError::new(
            "game_error",
            "the game ran no frame while the editor waited for one",
        ))
    }

    // Commands

    /// Registers a command. Its name must be `namespace.name`, and new.
    pub fn register(&mut self, spec: CommandSpec, handler: Handler) -> Result<(), ApiError> {
        check_spec(&spec)?;
        if self.commands.contains_key(&spec.name) {
            return Err(ApiError::new(
                "taken",
                format!("`{}` is registered already", spec.name),
            ));
        }
        self.commands.insert(
            spec.name.clone(),
            Command {
                spec,
                handler: Arc::from(handler),
                needs: &[],
                writes: false,
                owner: None,
            },
        );
        Ok(())
    }

    /// What runs plugins' code for their commands (the editor's app).
    pub fn set_plugin_code(&mut self, code: Arc<dyn PluginCode>) {
        self.code = Some(code);
    }

    /// `command.register`, by the plugin making the call: a command in its
    /// own namespace (a name alone is put in it), new or its own already
    /// (which it replaces), whose handler is a function the plugin has.
    fn register_plugins(&mut self, mut spec: CommandSpec, handler: String) -> Result<(), ApiError> {
        let Some(plugin) = self.callers.last().cloned() else {
            return Err(ApiError::new(
                "bad_call",
                "`command.register` names a plugin's function: only a plugin makes it (the editor's own commands are registered from Rust)",
            ));
        };
        let namespace = namespace(&plugin);
        if !spec.name.contains('.') {
            spec.name = format!("{namespace}.{}", spec.name);
        }
        check_spec(&spec)?;
        let (given, _) = spec.name.split_once('.').expect("checked");
        if given != namespace || namespace == "core" {
            return Err(ApiError::new(
                "bad_name",
                format!(
                    "plugin `{}` registers commands in its own namespace, `{namespace}.`, never another's or `core.`: `{}` isn't in it",
                    plugin.name(),
                    spec.name
                ),
            ));
        }
        let replaces = match self.commands.get(&spec.name) {
            Some(command) if command.owner.as_deref() == Some(namespace.as_str()) => true,
            Some(_) => {
                return Err(ApiError::new(
                    "taken",
                    format!("`{}` is registered already", spec.name),
                ));
            }
            None => false,
        };
        let size = serde_json::to_vec(&spec).map_or(usize::MAX, |s| s.len());
        if size > MAX_COMMAND_SPEC {
            return Err(ApiError::new(
                "too_large",
                format!(
                    "`{}`'s spec is {size} bytes, more than the {MAX_COMMAND_SPEC} a command's may take",
                    spec.name
                ),
            ));
        }
        let owned = self
            .commands
            .values()
            .filter(|c| c.owner.as_deref() == Some(namespace.as_str()))
            .count();
        if !replaces && owned >= MAX_COMMANDS_PER_PLUGIN {
            return Err(ApiError::new(
                "too_many_commands",
                format!(
                    "plugin `{}` has {MAX_COMMANDS_PER_PLUGIN} commands, the most a plugin may register",
                    plugin.name()
                ),
            ));
        }
        let Some(code) = self.code.clone() else {
            return Err(ApiError::new(
                "unavailable",
                "this editor runs no plugin code: plugins' commands need the editor's app",
            ));
        };
        if handler.starts_with("oxeon_") || !code.has(plugin.name(), &handler) {
            return Err(ApiError::new(
                "bad_handler",
                format!(
                    "plugin `{}` has no public function `{handler}` taking nothing and returning nothing, to run as `{}`",
                    plugin.name(),
                    spec.name
                ),
            ));
        }
        let owner = namespace;
        let name = spec.name.clone();
        self.commands.insert(
            spec.name.clone(),
            Command {
                spec,
                handler: Arc::new(move |editor: &mut Editor, args| {
                    editor.run_plugins(&code, &plugin, &handler, &name, args)
                }),
                needs: &[],
                writes: false,
                owner: Some(owner),
            },
        );
        Ok(())
    }

    /// Runs `plugin`'s command `name` (its function `function`) with
    /// `args`: its reply, `null` without one. Refused (`reentered`) while
    /// the plugin's code waits for this call further up: a command can't
    /// run itself, nor a chain of them come back to a plugin, so a chain
    /// is at most as long as there are plugins.
    fn run_plugins(
        &mut self,
        code: &Arc<dyn PluginCode>,
        plugin: &Plugin,
        function: &str,
        name: &str,
        args: Vec<Value>,
    ) -> Result<Value, ApiError> {
        if self.callers.iter().any(|p| p.name() == plugin.name()) {
            return Err(ApiError::new(
                "reentered",
                format!(
                    "`{name}` can't run now: plugin `{}`'s code is running already, waiting for this call (a command running itself, or a chain of commands coming back to it)",
                    plugin.name()
                ),
            ));
        }
        let size = serde_json::to_vec(&args).map_or(usize::MAX, |a| a.len());
        if size > MAX_COMMAND_VALUE {
            return Err(too_large_value(name, "arguments", size));
        }
        let depth = self.running.len();
        if depth >= MAX_COMMAND_DEPTH {
            return Err(ApiError::new(
                "too_deep",
                format!(
                    "`{name}` can't run now: {MAX_COMMAND_DEPTH} plugins' commands run already, one inside another, the most that may"
                ),
            ));
        }
        self.running.push(Running {
            plugin: plugin.name().to_owned(),
            args,
            reply: None,
        });
        let ran = code.run(self, plugin, function);
        let running = self.running.drain(depth..).next();
        ran?;
        running.and_then(|r| r.reply).unwrap_or(Ok(Value::Null))
    }

    /// The plugin's command that runs, if the plugin making the call is
    /// the one whose command it is.
    fn running_mine(&mut self, call: &str) -> Result<&mut Running, ApiError> {
        let caller = self.callers.last().map(|p| p.name().to_owned());
        match self.running.last_mut() {
            Some(running) if Some(&running.plugin) == caller.as_ref() => Ok(running),
            _ => Err(ApiError::new(
                "no_command",
                format!("`{call}` is for a plugin's command's handler, while it runs"),
            )),
        }
    }
}

/// A command's spec, checked: its name `namespace.name`, and only its last
/// argument `many`, its optional ones last.
fn check_spec(spec: &CommandSpec) -> Result<(), ApiError> {
    if !line::valid_name(&spec.name) {
        return Err(ApiError::new(
            "bad_name",
            format!(
                "`{}` isn't `namespace.name` (lowercase letters, digits and `_`)",
                spec.name
            ),
        ));
    }
    let args = &spec.args;
    let many_last = args.iter().rev().skip(1).all(|a| !a.many);
    let optional_last = args.windows(2).all(|w| w[0].optional <= w[1].optional);
    if !many_last || !optional_last {
        return Err(ApiError::new(
            "bad_name",
            "only the last argument may be `many`, and optional ones come last",
        ));
    }
    Ok(())
}

/// A plugin's commands' namespace: its package's name, `-` as `_` (as
/// Rust names a crate).
fn namespace(plugin: &Plugin) -> String {
    grants::namespace(plugin.name())
}

fn too_large_value(what: &str, part: &str, size: usize) -> ApiError {
    ApiError::new(
        "too_large",
        format!(
            "`{what}`'s {part} take {size} bytes as JSON, more than the {MAX_COMMAND_VALUE} a command's may"
        ),
    )
}

impl Editor {
    /// `command.list`, sorted by name.
    pub fn commands(&self) -> Vec<CommandSpec> {
        self.commands.values().map(|c| c.spec.clone()).collect()
    }

    /// A command's full name, from its full or short name.
    fn command_name(&self, name: &str) -> Result<String, ApiError> {
        if self.commands.contains_key(name) {
            return Ok(name.to_owned());
        }
        // A name alone the core has is the core's, whatever plugins add:
        // a plugin can't take `:get` from the user.
        let core = format!("core.{name}");
        if !name.contains('.') && self.commands.contains_key(&core) {
            return Ok(core);
        }
        let suffix = format!(".{name}");
        let found: Vec<&String> = if name.contains('.') {
            Vec::new()
        } else {
            self.commands
                .keys()
                .filter(|n| n.ends_with(&suffix))
                .collect()
        };
        match found[..] {
            [] => Err(ApiError::new(
                "unknown_command",
                format!("no command `{name}`"),
            )),
            [one] => Ok(one.clone()),
            _ => Err(ApiError::new(
                "ambiguous_command",
                format!(
                    "`{name}` is {}: name one in full",
                    found
                        .iter()
                        .map(|n| n.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            )),
        }
    }

    /// `command.run`: runs a command line; the command's value. An empty
    /// line does nothing.
    pub fn run_line(&mut self, line: &str) -> Result<Value, ApiError> {
        self.timed(|editor| editor.run_line_timed(line))
    }

    fn run_line_timed(&mut self, line: &str) -> Result<Value, ApiError> {
        let words = line::words(line)?;
        let Some((name, typed)) = words.split_first() else {
            return Ok(Value::Null);
        };
        let name = self.command_name(name)?;
        let command = &self.commands[&name];
        for &grant in command.needs {
            self.need(grant, &format!("`{name}`"))?;
        }
        if self.commands[&name].writes {
            self.not_in_event(&format!("`{name}`"))?;
        }
        let command = &self.commands[&name];
        let args = arguments(&command.spec, typed)?;
        let handler = command.handler.clone();
        handler(self, args)
    }

    /// Any call, as its message (`{ "call": "world.get", ... }`); its
    /// response, as JSON.
    pub fn call_json(&mut self, message: Value) -> Result<Value, ApiError> {
        let call: Call = serde_json::from_value(message)
            .map_err(|e| ApiError::new("bad_call", e.to_string()))?;
        self.call(call)
    }

    /// Any call; its response, as JSON.
    pub fn call(&mut self, call: Call) -> Result<Value, ApiError> {
        self.timed(|editor| editor.call_timed(call))
    }

    fn call_timed(&mut self, call: Call) -> Result<Value, ApiError> {
        for &grant in call.needs() {
            self.need(grant, &format!("`{}`", call.name()))?;
        }
        Ok(match call {
            Call::SessionAttach { address, token } => to_json(self.attach(&address, &token)?),
            Call::SessionDetach { session } => {
                self.detach(session)?;
                json!({})
            }
            Call::SessionList => to_json(self.sessions()),
            Call::SessionScene { session, path } => to_json(self.set_scene(session, &path)?),
            Call::SessionTiming { session } => to_json(self.timing(session)?),
            Call::WorldGet {
                session,
                entity,
                components,
            } => to_json(self.get(session, &entity, components)?),
            Call::WorldEntities {
                session,
                offset,
                limit,
            } => {
                let Entities { rows, truncated } = self.entities(session)?;
                // An offset past the rows read counts from the game's whole
                // list: the entities left out past the cap come after it too.
                let beyond = offset.unwrap_or(0).saturating_sub(rows.len() as u64);
                let (rows, after) = page(rows, offset, limit);
                to_json(Entities {
                    rows,
                    truncated: after + truncated.saturating_sub(beyond),
                })
            }
            Call::WorldGetResource { session, resource } => {
                to_json(self.get_resource(session, &resource)?)
            }
            Call::WorldSet {
                session,
                entity,
                component,
                resource,
                field,
                value,
            } => to_json(match (entity, component, resource) {
                (Some(entity), Some(component), None) => {
                    self.set(session, &entity, &component, field.as_deref(), value)?
                }
                (None, None, Some(resource)) => {
                    self.set_resource(session, &resource, field.as_deref(), value)?
                }
                _ => {
                    return Err(ApiError::new(
                        "bad_call",
                        "`world.set` takes an `entity` and its `component`, or a `resource`",
                    ));
                }
            }),
            Call::WorldSpawn {
                session,
                components,
            } => to_json(self.spawn(session, components)?),
            Call::LogList { offset, limit } => {
                let (entries, truncated) = page(self.log(), offset, limit);
                to_json(LogPage { entries, truncated })
            }
            Call::LogRevert { n } => to_json(self.revert(n)?),
            Call::LogRevertAll => to_json(self.revert_all()?),
            Call::LogKeep { n } => to_json(self.keep(n)?),
            Call::LogReplay { session } => to_json(self.replay(session)?),
            Call::LogStep => to_json(self.step()?),
            Call::LogBack => to_json(self.back()?),
            Call::LogReplayState => to_json(self.replay_state()),
            Call::LogReplayEnd => to_json(self.replay_end()?),
            Call::SceneMove {
                session,
                entity,
                id,
            } => to_json(self.move_to_scene(session, &entity, id)?),
            Call::CommandList => to_json(self.commands()),
            Call::CommandRun { line } => self.run_line(&line)?,
            Call::CommandRegister { spec, handler } => {
                self.register_plugins(spec, handler)?;
                json!({})
            }
            Call::CommandArgs => Value::Array(self.running_mine("command.args")?.args.clone()),
            Call::CommandReply { value, error } => {
                let size = serde_json::to_vec(&(&value, &error)).map_or(usize::MAX, |r| r.len());
                if size > MAX_COMMAND_VALUE {
                    return Err(too_large_value("command.reply", "reply", size));
                }
                let running = self.running_mine("command.reply")?;
                running.reply = Some(match error {
                    Some(error) => Err(error),
                    None => Ok(value.unwrap_or(Value::Null)),
                });
                json!({})
            }
            Call::UiPanel { name, title, dock } => to_json(self.open_panel(&name, &title, dock)?),
            Call::UiClose { name } => {
                self.close_panel(&name)?;
                json!({})
            }
            Call::UiPanels => to_json(self.panels()),
            Call::ThemeDefine { name, tokens } => {
                self.define_theme(&name, tokens)?;
                json!({})
            }
            Call::ThemeSet { name } => to_json(self.set_theme(&name)?),
            Call::ThemeGet => to_json(self.theme()),
            Call::ThemeList => to_json(self.themes()),
            Call::SelectionSet { session, entities } => {
                self.select(session, entities)?;
                self.selection_page(None, None)
            }
            Call::SelectionGet { offset, limit } => self.selection_page(offset, limit),
        })
    }
}

impl Editor {
    // Events

    /// Takes the oldest `max` events queued (at most), for the app to
    /// trigger in order; the rest wait for the next take.
    pub fn take_events(&mut self, max: usize) -> Vec<Event> {
        self.events.take(max)
    }

    /// Marks the app delivering events to plugins' observers, or done:
    /// meanwhile a plugin's call that would make an event (a write to a
    /// game, `session.attach`, `session.detach`), by the observer or by a
    /// command it runs, is refused (`in_event`), so observers feeding each
    /// other can't edit forever.
    pub fn set_delivering(&mut self, delivering: bool) {
        self.delivering = delivering;
    }

    /// Whether the app is delivering events ([`Editor::set_delivering`]).
    pub fn delivering(&self) -> bool {
        self.delivering
    }

    /// Refuses `what` (in backticks) to a plugin while events are delivered
    /// ([`Editor::set_delivering`]). Each call that writes checks it first,
    /// before it reads the game: a read failing first (`timed_out`, as a
    /// plugin's reads wait only [`brp::PLUGIN_TIMEOUT`]) would hide the
    /// refusal, so the plugin's outcome would hang on the game's speed.
    /// `brp` checks again, for a write made another way.
    fn not_in_event(&self, what: &str) -> Result<(), ApiError> {
        match self.callers.first() {
            Some(plugin) if self.delivering => Err(ApiError::new(
                "in_event",
                format!(
                    "plugin `{}` can't make {what} from an observer of the editor's events: it would make another event, and observers answering each other would never stop; make it from a system",
                    plugin.name()
                ),
            )),
            _ => Ok(()),
        }
    }
}

impl Editor {
    // Grants

    /// [`Editor::call`], made by `plugin`: refused with `not_granted` where
    /// it needs a grant the plugin hasn't. A call made while another
    /// plugin's runs (a command of one, run by another) may do only what
    /// both may.
    pub fn call_as(&mut self, plugin: &Plugin, call: Call) -> Result<Value, ApiError> {
        /// Takes the plugin off the callers when the call ends, even by
        /// a panic, so a caught panic can't leave its grants in place.
        struct As<'a>(&'a mut Editor);
        impl Drop for As<'_> {
            fn drop(&mut self) {
                self.0.callers.pop();
            }
        }
        if self.uninstalling(plugin.name()) {
            // Uninstalled, its module still in the app's world until the
            // frame ends: nothing it does takes effect.
            return Err(ApiError::new(
                "not_granted",
                format!("plugin `{}` was uninstalled", plugin.name()),
            ));
        }
        self.callers.push(plugin.clone());
        let editor = As(self);
        editor.0.call(call)
    }

    /// [`Editor::call_json`], made by `plugin`, as [`Editor::call_as`].
    pub fn call_json_as(&mut self, plugin: &Plugin, message: Value) -> Result<Value, ApiError> {
        let call: Call = serde_json::from_value(message)
            .map_err(|e| ApiError::new("bad_call", e.to_string()))?;
        self.call_as(plugin, call)
    }

    /// Refuses `what` (in backticks) to every plugin: what only the user
    /// may do, whatever a plugin's grants.
    fn user_only(&self, what: &str) -> Result<(), ApiError> {
        match self.callers.first() {
            None => Ok(()),
            Some(plugin) => Err(ApiError::new(
                "not_granted",
                format!(
                    "plugin `{}` can't run {what}: only the user installs plugins and approves their grants, whatever a plugin's grants",
                    plugin.name()
                ),
            )),
        }
    }

    // Plugins

    fn config(&self) -> Result<&Path, ApiError> {
        self.config.as_deref().ok_or_else(|| {
            ApiError::new(
                "no_config",
                "the editor has no configuration folder to install plugins in: start it with `--config <folder>`",
            )
        })
    }

    /// `core.inspect`: what the plugin at `source` (a folder, or
    /// `git+<url>`) asks for. Only the user's.
    pub fn inspect(&mut self, source: &str) -> Result<Asks, ApiError> {
        self.user_only("`core.inspect`")?;
        install::inspect(self.config()?, source)
    }

    /// `core.install`: installs the plugin at `source` with the grants
    /// `approved` and the machine's grants `machine` (each kind whole),
    /// each one it asks for, recording them in `Plugins.lock`. A folder
    /// given `digest` (`:inspect`'s, `sha256:..`) is installed only if its
    /// files still have it, else `changed`. Only the user's.
    pub fn install(
        &mut self,
        source: &str,
        digest: Option<&str>,
        approved: &[EditorGrant],
        machine: &[MachineGrant],
    ) -> Result<Installed, ApiError> {
        self.user_only("`core.install`")?;
        install::install(self.config()?, source, digest, approved, machine)
    }

    /// `core.uninstall`: removes the plugin `name` from `Plugins.lock`,
    /// giving its entry as it was. Its panels close and its commands go
    /// now, as when a reload unloads it ([`Editor::plugin_unloaded`]); the
    /// app takes it out of its world ([`Editor::take_uninstalled`]). Only
    /// the user's. Nothing depends on an installed plugin: one used as a
    /// library is compiled into the plugin using it, from that plugin's
    /// folder or a commit its `Oxeon.lock` names.
    pub fn uninstall(&mut self, name: &str) -> Result<Installed, ApiError> {
        self.user_only("`core.uninstall`")?;
        let entry = install::uninstall(self.config()?, name)?;
        self.plugin_unloaded(name);
        if !self.uninstalled.iter().any(|n| n == name) {
            self.uninstalled.push(name.to_owned());
        }
        Ok(entry)
    }

    /// Whether the plugin `name` was uninstalled since the app last took
    /// the plugins uninstalled ([`Editor::take_uninstalled`]): its calls
    /// are refused.
    pub fn uninstalling(&self, name: &str) -> bool {
        self.uninstalled.iter().any(|n| n == name)
    }

    /// The plugins uninstalled since the last time, for the app to stop
    /// running and watching. Until it takes them, their calls are refused.
    pub fn take_uninstalled(&mut self) -> Vec<String> {
        std::mem::take(&mut self.uninstalled)
    }

    /// The installed plugins, by name, as `Plugins.lock` has them: reads
    /// only the lockfile.
    pub fn installed(&self) -> Result<Vec<Installed>, ApiError> {
        self.user_only("`core.plugins`")?;
        install::installed(self.config()?)
    }

    /// `core.plugins`: [`Editor::installed`], a folder plugin whose files
    /// aren't the ones installed marked `changed` (each folder's files are
    /// read for its digest).
    pub fn plugins(&self) -> Result<Vec<Installed>, ApiError> {
        self.user_only("`core.plugins`")?;
        install::plugins(self.config()?)
    }

    /// The installed plugin `name`, with the grants the user approved that
    /// it still asks for; refused if it asks for more than was approved,
    /// or targets an API level this editor doesn't support.
    pub fn plugin(&self, name: &str) -> Result<Plugin, ApiError> {
        install::load(self.config()?, name)
    }

    /// [`Editor::plugin`], with the folder its package is in, at its locked
    /// commit for a git plugin: what the editor's app compiles and loads.
    pub fn plugin_package(&self, name: &str) -> Result<PluginPackage, ApiError> {
        install::package(self.config()?, name)
    }

    /// Whether the call that runs may do what `grant` allows: `what` (in
    /// backticks) is what needs it, for the refusal.
    fn need(&self, grant: EditorGrant, what: &str) -> Result<(), ApiError> {
        match self.callers.iter().find(|p| !p.has(grant)) {
            None => Ok(()),
            Some(plugin) => Err(grants::not_granted(plugin, grant, what)),
        }
    }
}

fn no_scene(session: SessionId) -> ApiError {
    ApiError::new(
        "no_scene",
        format!(
            "session {session} has no scene file: name it with `session.scene` (`:scene <path>`)"
        ),
    )
}

/// The components `scene.move` leaves out, with why: Bevy's hierarchy,
/// whose entities the file doesn't have, and what Bevy computes from other
/// components (each one the required component of one the file holds, so
/// the loader adds it back).
const LEFT_OUT: [(&str, &str); 6] = [
    ("bevy_ecs::hierarchy::ChildOf", HIERARCHY),
    ("bevy_ecs::hierarchy::Children", HIERARCHY),
    (
        "bevy_transform::components::global_transform::GlobalTransform",
        COMPUTED,
    ),
    (
        "bevy_transform::components::transform::TransformTreeChanged",
        COMPUTED,
    ),
    ("bevy_camera::visibility::InheritedVisibility", COMPUTED),
    ("bevy_camera::visibility::ViewVisibility", COMPUTED),
];
const HIERARCHY: &str = "it names other entities, which the scene file doesn't have";

/// BRP's method spawning an entity (`world.spawn`; reverting it is the
/// companion's `DESPAWN_UNLINKED_METHOD`).
const SPAWN_METHOD: &str = "world.spawn_entity";

/// The components `world.spawn` refuses, with why: the companion's (an
/// entity's stable id, which names one entity; its marker of Bevy's own
/// entities), Bevy's marker of its resources, and `Children`, which would
/// take the entities it lists from their parent (and a despawn of the
/// copy, reverting it, would despawn them); Bevy's `Window` and
/// `PrimaryWindow`, which would open an OS window or break the game's
/// queries of its one primary window; and `Disabled`, which hides the
/// entity from `world.entities`, other plugins and the game's queries.
const NOT_SPAWNED: [(&str, &str); 7] = [
    (
        STABLE_ID_TYPE_PATH,
        "a stable id names one entity: `scene.move` gives a spawned entity one",
    ),
    (
        oxeon_editor_protocol::INTERNAL_TYPE_PATH,
        "it marks Bevy's own entities, for the editor's companion",
    ),
    (
        "bevy_ecs::resource::IsResource",
        "it marks the entities Bevy keeps resources in",
    ),
    (
        bevy::CHILDREN,
        "it would take its entities from their parent: spawn each child with `ChildOf`",
    ),
    (
        "bevy_window::window::Window",
        "it would open a window of the operating system's",
    ),
    (
        "bevy_window::window::PrimaryWindow",
        "the game's queries of its primary window expect one",
    ),
    (
        "bevy_ecs::entity_disabling::Disabled",
        "it would hide the entity from `world.entities`, other plugins and the game's queries",
    ),
];

/// Refuses (`bad_argument`) components `world.spawn` doesn't spawn: none,
/// or one of [`NOT_SPAWNED`].
fn spawnable(components: &serde_json::Map<String, Value>) -> Result<(), ApiError> {
    if components.is_empty() {
        return Err(ApiError::new(
            "bad_argument",
            "`world.spawn` needs at least one component",
        ));
    }
    match NOT_SPAWNED
        .iter()
        .find(|(path, _)| components.contains_key(*path))
    {
        Some((path, why)) => Err(ApiError::new(
            "bad_argument",
            format!("`world.spawn` can't spawn `{path}`: {why}"),
        )),
        None => Ok(()),
    }
}
const COMPUTED: &str = "Bevy computes it";

fn replaying(session: SessionId) -> ApiError {
    ApiError::new(
        "replaying",
        format!(
            "a replay of the edit log runs in session {session}: only its steps change the game until `log.replay_end`"
        ),
    )
}

/// Where an edit is: a component of an entity, or a resource.
enum Place {
    Component { bits: u64, component: String },
    Resource(String),
}

impl Place {
    fn of(entry: &LogEntry) -> Place {
        match (&entry.resource, entry.entity, &entry.component) {
            (Some(resource), _, _) => Place::Resource(resource.clone()),
            (None, Some(bits), Some(component)) => Place::Component {
                bits,
                component: component.clone(),
            },
            _ => unreachable!("the log's entries are of a component or a resource"),
        }
    }

    fn type_path(&self) -> &str {
        match self {
            Place::Component { component, .. } => component,
            Place::Resource(resource) => resource,
        }
    }
}

/// The edit's entity, component or resource is gone from the game.
fn gone(error: &ApiError) -> bool {
    matches!(
        error.code.as_str(),
        "no_entity" | "no_component" | "no_resource"
    )
}

fn skip(n: u32, error: ApiError) -> Skipped {
    Skipped {
        n,
        code: error.code,
        message: error.message,
    }
}

fn to_json(value: impl serde::Serialize) -> Value {
    serde_json::to_value(value).expect("API values serialize")
}

/// The companion's refusal: a wrong token, or a companion of another
/// protocol (one that took the token as `Bearer` refuses signed requests).
const REFUSED: &str = "the game refused the token, or another program holds the game's port (or the game's companion is from an older Oxeon editor)";

/// The game's refusal, signed: the token is right.
const REFUSED_REQUEST: &str = "the game refused the request: its clock and the editor's differ by more than a minute, or it has had too many requests in the last minutes";

/// An answer on `address` not signed with the token: nothing of it is
/// kept, as when a server isn't the companion.
fn not_the_game(address: &impl std::fmt::Display) -> ApiError {
    ApiError::new(
        "not_the_game",
        format!(
            "the answer on {address} isn't the game's: another program may hold its port (one started before the game, or after it ended)"
        ),
    )
}

fn lost(session: &Session) -> ApiError {
    ApiError::new(
        "lost",
        format!(
            "session {} ({}) stopped answering",
            session.id, session.address
        ),
    )
}

/// The value at `field` in a component's value: keys and array indices
/// separated by `.`; all of it without a field.
fn at<'v>(value: &'v mut Value, field: Option<&str>) -> Result<&'v mut Value, ApiError> {
    let Some(field) = field else {
        return Ok(value);
    };
    let mut here = value;
    for key in field.split('.') {
        let next = match here {
            Value::Object(map) => map.get_mut(key),
            Value::Array(items) => key.parse::<usize>().ok().and_then(|i| items.get_mut(i)),
            _ => None,
        };
        here = next.ok_or_else(|| {
            ApiError::new(
                "no_field",
                format!("the value has no field `{field}` (`{key}` isn't in it)"),
            )
        })?;
    }
    Ok(here)
}

/// BRP reflect paths for `field` of a component's value: `.key` for a
/// key, `[i]` for an array index (the second path names a vector's `x`,
/// `y`, `z`, `w` instead, for a type that reflects as a struct but shows as
/// an array). All of it is the empty path.
fn brp_paths(whole: &mut Value, field: Option<&str>) -> Result<Vec<String>, ApiError> {
    let Some(field) = field else {
        return Ok(vec![String::new()]);
    };
    at(whole, Some(field))?;
    let (mut index, mut named) = (String::new(), String::new());
    let mut here = &*whole;
    for key in field.split('.') {
        match here {
            Value::Array(items) => {
                let i: usize = key.parse().expect("`at` checked the index");
                index.push_str(&format!("[{i}]"));
                named.push_str(&match ["x", "y", "z", "w"].get(i) {
                    Some(name) if items.len() <= 4 => format!(".{name}"),
                    _ => format!("[{i}]"),
                });
                here = &items[i];
            }
            _ => {
                index.push_str(&format!(".{key}"));
                named.push_str(&format!(".{key}"));
                here = &here[key];
            }
        }
    }
    let mut paths = vec![index];
    if named != paths[0] {
        paths.push(named);
    }
    Ok(paths)
}

/// Two values from the game are the same. Numbers compare as numbers
/// (`100` is `100.0`). Most of a game's numbers are `f32`, so a number the
/// game echoes after rounding to `f32` (one that survives a trip through
/// `f32`) matches the `f32` of what was written: `0.1` is the game's
/// `0.10000000149011612`. When neither side survives the trip (an `f64`
/// field), or an integer that `f32` can't hold meets a fraction, they must
/// be equal exactly: `f64` drift is a change.
fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => {
            // Two integers are equal as they are; with a fraction, as numbers.
            if !x.is_f64() && !y.is_f64() {
                return x == y;
            }
            let fits = |v: f64| f64::from(v as f32) == v;
            match (x.as_f64(), y.as_f64()) {
                (Some(a), Some(b)) if a == b => true,
                (Some(a), Some(b)) => {
                    // An integer must be exact in `f32`; a fraction needs
                    // one side that already is.
                    let ints_fit = (x.is_f64() || fits(a)) && (y.is_f64() || fits(b));
                    ints_fit && (fits(a) || fits(b)) && a as f32 == b as f32
                }
                _ => false,
            }
        }
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(x, y)| same(x, y))
        }
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len() && x.iter().all(|(k, v)| y.get(k).is_some_and(|w| same(v, w)))
        }
        _ => a == b,
    }
}

/// A `Name` as BRP gives it: a string (its `Serialize`), or the struct
/// reflection writes without it.
fn name(value: &Value) -> Option<String> {
    match value {
        Value::String(name) => Some(name.clone()),
        Value::Object(fields) => fields.get("name")?.as_str().map(str::to_owned),
        _ => None,
    }
}

/// A `ChildOf`'s entity: the bits, alone or as its one field.
fn parent(value: &Value) -> Option<u64> {
    match value {
        Value::Array(fields) if fields.len() == 1 => fields[0].as_u64(),
        Value::Object(fields) if fields.len() == 1 => fields.values().next()?.as_u64(),
        value => value.as_u64(),
    }
}

/// A `StableId`'s string, however the game's reflection writes it.
fn stable_id(value: &Value) -> Option<&str> {
    match value {
        Value::String(id) => Some(id),
        Value::Array(fields) if fields.len() == 1 => fields[0].as_str(),
        _ => None,
    }
}

/// An address on this machine: `host:port`, the host `127.0.0.1`, `::1`
/// (as `[::1]`) or `localhost`.
fn loopback(address: &str) -> Result<SocketAddr, ApiError> {
    let bad = || ApiError::new("bad_argument", format!("`{address}` isn't `host:port`"));
    let (host, port) = address.rsplit_once(':').ok_or_else(bad)?;
    let port: u16 = port.parse().map_err(|_| bad())?;
    let ip: IpAddr = match host {
        "localhost" => Ipv4Addr::LOCALHOST.into(),
        host => host
            .trim_start_matches('[')
            .trim_end_matches(']')
            .parse()
            .map_err(|_| {
                ApiError::new(
                    "not_local",
                    format!("`{host}`: only games on this machine can be attached"),
                )
            })?,
    };
    // The companion's own names for itself (it checks `Host`).
    if ip != IpAddr::from(Ipv4Addr::LOCALHOST) && ip != IpAddr::from(std::net::Ipv6Addr::LOCALHOST)
    {
        return Err(ApiError::new(
            "not_local",
            format!("{ip}: only games on this machine can be attached"),
        ));
    }
    Ok(SocketAddr::new(ip, port))
}

/// The typed words as a command's arguments, checked against its spec.
fn arguments(spec: &CommandSpec, typed: &[String]) -> Result<Vec<Value>, ApiError> {
    let usage = || {
        let args: Vec<String> = spec
            .args
            .iter()
            .map(|a| {
                let mark = match (a.optional, a.many) {
                    (true, true) => "*",
                    (false, true) => "+",
                    (true, false) => "?",
                    (false, false) => "",
                };
                format!("<{}>{mark}", a.name)
            })
            .collect();
        ApiError::new(
            "bad_argument",
            format!("usage: {} {}", spec.name, args.join(" ")),
        )
    };
    let required = spec.args.iter().filter(|a| !a.optional).count();
    let many = spec.args.last().is_some_and(|a| a.many);
    if typed.len() < required || (!many && typed.len() > spec.args.len()) {
        return Err(usage());
    }
    typed
        .iter()
        .enumerate()
        .map(|(i, word)| {
            let arg = spec.args.get(i).or(spec.args.last()).ok_or_else(usage)?;
            argument(arg, word)
        })
        .collect()
}

fn argument(arg: &ArgSpec, word: &str) -> Result<Value, ApiError> {
    let bad = |what: &str| {
        ApiError::new(
            "bad_argument",
            format!("<{}>: `{word}` isn't {what}", arg.name),
        )
    };
    Ok(match arg.kind {
        ArgKind::String => Value::String(word.to_owned()),
        ArgKind::Integer => json!(word.parse::<i64>().map_err(|_| bad("an integer"))?),
        ArgKind::Session => json!(word.parse::<SessionId>().map_err(|_| bad("a session"))?),
        ArgKind::Entity => to_json(match word.strip_prefix('#') {
            Some(id) if !id.is_empty() => EntityRef::Id { id: id.to_owned() },
            _ => EntityRef::Entity {
                entity: bevy::parse(word)
                    .ok_or_else(|| bad("an entity (`12v0`, or `#id` for a stable id)"))?,
            },
        }),
    })
}

fn entity_arg(value: &Value) -> EntityRef {
    serde_json::from_value(value.clone()).expect("the command line made it")
}

/// The full type paths of the components named in `names`: a full path, or
/// the last part of one of the entity's own.
fn component_names(
    editor: &mut Editor,
    index: usize,
    bits: u64,
    names: &[Value],
) -> Result<Vec<String>, ApiError> {
    let names: Vec<&str> = names.iter().filter_map(Value::as_str).collect();
    if names.iter().all(|n| n.contains("::")) {
        return Ok(names.into_iter().map(str::to_owned).collect());
    }
    let paths = editor.component_paths(index, bits)?;
    names
        .into_iter()
        .map(|name| {
            if name.contains("::") {
                return Ok(name.to_owned());
            }
            let suffix = format!("::{name}");
            let found: Vec<&String> = paths.iter().filter(|p| p.ends_with(&suffix)).collect();
            match found[..] {
                [one] => Ok(one.clone()),
                [] => Err(ApiError::new(
                    "bad_argument",
                    format!("{} has no component `{name}`", bevy::display(bits)),
                )),
                _ => Err(ApiError::new(
                    "bad_argument",
                    format!(
                        "`{name}` is {}: name one in full",
                        found
                            .iter()
                            .map(|p| p.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                )),
            }
        })
        .collect()
}

/// The full type path of the resource named `name`: a full path, or the
/// last part of one of the game's.
fn resource_name(editor: &mut Editor, index: usize, name: &str) -> Result<String, ApiError> {
    if name.contains("::") {
        return Ok(name.to_owned());
    }
    let suffix = format!("::{name}");
    let paths = editor.resource_paths(index)?;
    let found: Vec<&String> = paths.iter().filter(|p| p.ends_with(&suffix)).collect();
    match found[..] {
        [one] => Ok(one.clone()),
        [] => Err(ApiError::new(
            "bad_argument",
            format!("the game has no resource `{name}`"),
        )),
        _ => Err(ApiError::new(
            "bad_argument",
            format!(
                "`{name}` is {}: name one in full",
                found
                    .iter()
                    .map(|p| p.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        )),
    }
}

/// A component typed with a field after it (`Transform.translation.1`):
/// the field starts at the first `.` after the type path's last `::`.
fn split_field(typed: &str) -> (&str, Option<&str>) {
    let start = typed.rfind("::").map_or(0, |i| i + 2);
    match typed[start..].find('.') {
        Some(dot) => (&typed[..start + dot], Some(&typed[start + dot + 1..])),
        None => (typed, None),
    }
}

/// Whether the core's command `name` writes to a game or changes the
/// sessions or the selection, so makes an event (`replay_end` only ends
/// the replay). (`:select #id` reads the game before it selects.)
fn core_writes(name: &str) -> bool {
    matches!(
        name.strip_prefix("core.").unwrap_or(name),
        "attach"
            | "detach"
            | "set"
            | "set_resource"
            | "revert"
            | "revert_all"
            | "replay"
            | "step"
            | "back"
            | "move"
            | "select"
    )
}

/// Level 0's core commands (`docs/editor/API.md`).
/// The grants a plugin needs to run one of the core's commands: those of
/// the call it makes.
fn core_needs(name: &str) -> &'static [EditorGrant] {
    use EditorGrant::{Edit, Read, Scene, Sessions};
    match name.strip_prefix("core.").unwrap_or(name) {
        "attach" | "detach" => &[Sessions],
        "sessions" | "get" | "entities" | "select" | "resource" | "timing" | "log" => &[Read],
        "set" | "set_resource" | "revert" | "revert_all" | "replay" | "step" | "back"
        | "replay_end" => &[Edit],
        "keep" => &[Read, Scene],
        "move" => &[Edit, Scene],
        "scene" => &[Scene],
        // Only the user's, whatever a plugin's grants.
        "help" | "inspect" | "install" | "uninstall" | "plugins" | "hide" | "show" => &[],
        // As `ui.panels`, and `theme.set`.
        "panels" | "theme" => &[],
        _ => unreachable!("the core's command `{name}` has no grants listed"),
    }
}

fn core_commands(editor: &mut Editor) {
    let command = |name: &str, summary: &str, args: Vec<ArgSpec>| CommandSpec {
        name: format!("core.{name}"),
        summary: summary.to_owned(),
        args,
    };
    let core: [(CommandSpec, Handler); 29] = [
        (
            command(
                "attach",
                "Attach to a game: its companion's address and token.",
                vec![
                    ArgSpec::new("address", ArgKind::String),
                    ArgSpec::new("token", ArgKind::String),
                ],
            ),
            Box::new(|editor, args| {
                let (address, token) = (args[0].as_str(), args[1].as_str());
                Ok(to_json(editor.attach(
                    address.unwrap_or_default(),
                    token.unwrap_or_default(),
                )?))
            }),
        ),
        (
            command(
                "detach",
                "Detach from a game (the current one by default); it keeps running.",
                vec![ArgSpec::new("session", ArgKind::Session).optional()],
            ),
            Box::new(|editor, args| {
                let session = match args.first().and_then(Value::as_u64) {
                    Some(session) => session as SessionId,
                    None => editor.current()?,
                };
                editor.detach(session)?;
                Ok(json!({}))
            }),
        ),
        (
            command("sessions", "The games attached to.", vec![]),
            Box::new(|editor, _| Ok(to_json(editor.sessions()))),
        ),
        (
            command(
                "get",
                "Read an entity of the current game: all its components, or the ones named.",
                vec![
                    ArgSpec::new("entity", ArgKind::Entity),
                    ArgSpec::new("component", ArgKind::String).optional().many(),
                ],
            ),
            Box::new(|editor, args| {
                let session = editor.current()?;
                let index = editor.index(session)?;
                let entity = entity_arg(&args[0]);
                let bits = editor.resolve(index, &entity)?;
                let components = match &args[1..] {
                    [] => None,
                    names => Some(component_names(editor, index, bits, names)?),
                };
                Ok(to_json(editor.read(index, &entity, bits, components)?))
            }),
        ),
        (
            command(
                "set",
                "Change a component of an entity of the current game, or a field of it (`Transform.translation.1`), recorded in the edit log.",
                vec![
                    ArgSpec::new("entity", ArgKind::Entity),
                    ArgSpec::new("component", ArgKind::String),
                    ArgSpec::new("value", ArgKind::String),
                ],
            ),
            Box::new(|editor, args| {
                let session = editor.current()?;
                let index = editor.index(session)?;
                let entity = entity_arg(&args[0]);
                let bits = editor.resolve(index, &entity)?;
                let typed = args[1].as_str().unwrap_or_default();
                let (name, field) = split_field(typed);
                let component = component_names(editor, index, bits, &[json!(name)])?.remove(0);
                let word = args[2].as_str().unwrap_or_default();
                let value = serde_json::from_str(word).unwrap_or_else(|_| json!(word));
                Ok(to_json(
                    editor.set(session, &entity, &component, field, value)?,
                ))
            }),
        ),
        (
            command(
                "resource",
                "Read a resource of the current game.",
                vec![ArgSpec::new("resource", ArgKind::String)],
            ),
            Box::new(|editor, args| {
                let session = editor.current()?;
                let index = editor.index(session)?;
                let name = args[0].as_str().unwrap_or_default();
                let resource = resource_name(editor, index, name)?;
                Ok(to_json(editor.resource(index, &resource)?))
            }),
        ),
        (
            command(
                "set_resource",
                "Change a resource of the current game, or a field of it (`Rules.lives`), recorded in the edit log.",
                vec![
                    ArgSpec::new("resource", ArgKind::String),
                    ArgSpec::new("value", ArgKind::String),
                ],
            ),
            Box::new(|editor, args| {
                let session = editor.current()?;
                let index = editor.index(session)?;
                let (name, field) = split_field(args[0].as_str().unwrap_or_default());
                let resource = resource_name(editor, index, name)?;
                let word = args[1].as_str().unwrap_or_default();
                let value = serde_json::from_str(word).unwrap_or_else(|_| json!(word));
                Ok(to_json(
                    editor.set_resource(session, &resource, field, value)?,
                ))
            }),
        ),
        (
            command("log", "The edit log, oldest first.", vec![]),
            Box::new(|editor, _| Ok(to_json(editor.log()))),
        ),
        (
            command(
                "revert",
                "Undo an edit of the log, by its number.",
                vec![ArgSpec::new("n", ArgKind::Integer)],
            ),
            Box::new(|editor, args| {
                let n = args[0].as_u64().and_then(|n| u32::try_from(n).ok());
                let n =
                    n.ok_or_else(|| ApiError::new("no_edit", format!("no edit {}", args[0])))?;
                Ok(to_json(editor.revert(n)?))
            }),
        ),
        (
            command(
                "revert_all",
                "Undo every edit in the game, newest first: the game as built.",
                vec![],
            ),
            Box::new(|editor, _| Ok(to_json(editor.revert_all()?))),
        ),
        (
            command(
                "keep",
                "Keep an edit of the log, by its number: write it into the game's scene file.",
                vec![ArgSpec::new("n", ArgKind::Integer)],
            ),
            Box::new(|editor, args| {
                let n = args[0].as_u64().and_then(|n| u32::try_from(n).ok());
                let n =
                    n.ok_or_else(|| ApiError::new("no_edit", format!("no edit {}", args[0])))?;
                Ok(to_json(editor.keep(n)?))
            }),
        ),
        (
            command(
                "replay",
                "Replay the edit log one edit at a time, in the current game by default: every edit reverted first.",
                vec![ArgSpec::new("session", ArgKind::Session).optional()],
            ),
            Box::new(|editor, args| {
                let session = match args.first().and_then(Value::as_u64) {
                    Some(session) => session as SessionId,
                    None => editor.current()?,
                };
                Ok(to_json(editor.replay(session)?))
            }),
        ),
        (
            command("step", "Apply the replay's next edit.", vec![]),
            Box::new(|editor, _| Ok(to_json(editor.step()?))),
        ),
        (
            command("back", "Revert the replay's current edit.", vec![]),
            Box::new(|editor, _| Ok(to_json(editor.back()?))),
        ),
        (
            command(
                "replay_end",
                "End the replay, leaving the game as it is.",
                vec![],
            ),
            Box::new(|editor, _| Ok(to_json(editor.replay_end()?))),
        ),
        (
            command(
                "move",
                "Move an entity the game's code spawns into the scene file, under a stable id (its own, or `id`).",
                vec![
                    ArgSpec::new("entity", ArgKind::Entity),
                    ArgSpec::new("id", ArgKind::String).optional(),
                ],
            ),
            Box::new(|editor, args| {
                let session = editor.current()?;
                let id = args.get(1).and_then(Value::as_str).map(str::to_owned);
                Ok(to_json(editor.move_to_scene(
                    session,
                    &entity_arg(&args[0]),
                    id,
                )?))
            }),
        ),
        (
            command(
                "scene",
                "Name the current game's scene file, where kept edits go.",
                vec![ArgSpec::new("path", ArgKind::String)],
            ),
            Box::new(|editor, args| {
                let session = editor.current()?;
                Ok(to_json(editor.set_scene(
                    session,
                    args[0].as_str().unwrap_or_default(),
                )?))
            }),
        ),
        (
            command(
                "timing",
                "The game's time per frame (the current game by default), and the editor's share of it.",
                vec![ArgSpec::new("session", ArgKind::Session).optional()],
            ),
            Box::new(|editor, args| {
                let session = match args.first().and_then(Value::as_u64) {
                    Some(session) => session as SessionId,
                    None => editor.current()?,
                };
                Ok(to_json(editor.timing(session)?))
            }),
        ),
        (
            command(
                "entities",
                "Every entity of the game (the current one by default), with its stable id, name and parent.",
                vec![ArgSpec::new("session", ArgKind::Session).optional()],
            ),
            Box::new(|editor, args| {
                let session = match args.first().and_then(Value::as_u64) {
                    Some(session) => session as SessionId,
                    None => editor.current()?,
                };
                Ok(to_json(editor.entities(session)?))
            }),
        ),
        (
            command(
                "select",
                "Select entities of the current game, for the panels that follow the selection; none selects nothing.",
                vec![ArgSpec::new("entity", ArgKind::Entity).optional().many()],
            ),
            Box::new(|editor, args| {
                let session = editor.current()?;
                let index = editor.index(session)?;
                let entities = args
                    .iter()
                    .map(|arg| editor.resolve(index, &entity_arg(arg)))
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(to_json(editor.select(session, entities)?))
            }),
        ),
        (
            command(
                "inspect",
                "What a plugin asks for: its folder, or `git+<url>` (with `?branch=..`, `?tag=..` or `?rev=..`).",
                vec![ArgSpec::new("source", ArgKind::String)],
            ),
            Box::new(|editor, args| {
                let source = args[0].as_str().unwrap_or_default();
                Ok(to_json(editor.inspect(source)?))
            }),
        ),
        (
            command(
                "install",
                "Install a plugin (as for `inspect`) with the grants named, each one it asks for; installing again updates it. A folder given `sha256:..` (as `inspect` gives it) is installed only if its files are still those.",
                vec![
                    ArgSpec::new("source", ArgKind::String),
                    ArgSpec::new("grant", ArgKind::String).optional().many(),
                ],
            ),
            Box::new(|editor, args| {
                let source = args[0].as_str().unwrap_or_default().to_owned();
                let mut grants = Vec::new();
                let mut machine = Vec::new();
                let mut digest = None;
                for g in &args[1..] {
                    if let Some(d) = g.as_str().filter(|g| g.starts_with("sha256:")) {
                        if digest.replace(d).is_some() {
                            return Err(ApiError::new("bad_argument", "one digest at most"));
                        }
                        continue;
                    }
                    if let Some(m) = g.as_str().and_then(MachineGrant::named) {
                        machine.push(m);
                        continue;
                    }
                    grants.push(serde_json::from_value::<EditorGrant>(g.clone()).map_err(|_| {
                        ApiError::new(
                            "bad_argument",
                            format!(
                                "{g} isn't a grant: `read`, `edit`, `sessions`, `scene` or `full`, or the machine's `fs`, `net` or `process`"
                            ),
                        )
                    })?);
                }
                Ok(to_json(editor.install(&source, digest, &grants, &machine)?))
            }),
        ),
        (
            command(
                "uninstall",
                "Remove an installed plugin: it stops running, its panels close and its commands go.",
                vec![ArgSpec::new("plugin", ArgKind::String)],
            ),
            Box::new(|editor, args| {
                let name = args[0].as_str().unwrap_or_default().to_owned();
                Ok(to_json(editor.uninstall(&name)?))
            }),
        ),
        (
            command(
                "plugins",
                "The installed plugins, with their approved grants (`changed`: a folder's files aren't the ones installed).",
                vec![],
            ),
            Box::new(|editor, _| Ok(to_json(editor.plugins()?))),
        ),
        (
            command(
                "theme",
                "Make a theme the current one: every panel restyles.",
                vec![ArgSpec::new("theme", ArgKind::String)],
            ),
            Box::new(|editor, args| editor.theme_command(args[0].as_str().unwrap_or_default())),
        ),
        (
            command("panels", "The panels, by name, and their docks.", vec![]),
            Box::new(|editor, _| Ok(to_json(editor.panels()))),
        ),
        (
            command(
                "hide",
                "Hide a panel: its nodes stay, and its plugin runs on.",
                vec![ArgSpec::new("panel", ArgKind::String)],
            ),
            Box::new(|editor, args| editor.show_panel(args[0].as_str().unwrap_or_default(), false)),
        ),
        (
            command(
                "show",
                "Show a hidden panel again.",
                vec![ArgSpec::new("panel", ArgKind::String)],
            ),
            Box::new(|editor, args| editor.show_panel(args[0].as_str().unwrap_or_default(), true)),
        ),
        (
            command(
                "help",
                "A command's arguments, or every command.",
                vec![ArgSpec::new("command", ArgKind::String).optional()],
            ),
            Box::new(|editor, args| match args.first().and_then(Value::as_str) {
                Some(name) => {
                    let name = editor.command_name(name)?;
                    Ok(to_json(&editor.commands[&name].spec))
                }
                None => Ok(Value::Array(
                    editor
                        .commands()
                        .into_iter()
                        .map(|c| json!({ "name": c.name, "summary": c.summary }))
                        .collect(),
                )),
            }),
        ),
    ];
    for (spec, handler) in core {
        let needs = core_needs(&spec.name);
        editor
            .register(spec.clone(), handler)
            .expect("the core's commands are valid");
        let command = editor.commands.get_mut(&spec.name).expect("registered");
        command.needs = needs;
        command.writes = core_writes(&spec.name);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_compare_by_the_precision_they_have() {
        // An integer is a float of the same value.
        assert!(same(&json!(100), &json!(100.0)));
        // An `f32` echoed by the game is the `f32` of what was typed.
        assert!(same(&json!(0.1), &json!(f64::from(0.1_f32))));
        // `f64` drift is a change, as is an integer `f32` can't hold.
        assert!(!same(&json!(0.1), &json!(0.1 + 1e-12)));
        assert!(!same(&json!(16_777_217), &json!(16_777_216.0)));
        assert!(!same(&json!(3), &json!(3.5)));
        assert!(same(&json!([1, 0.5]), &json!([1.0, 0.5])));
    }

    #[test]
    fn paths_into_a_value() {
        let mut v = json!({ "at": [1, 2], "p": { "q": 1 } });
        assert_eq!(
            brp_paths(&mut v, Some("at.1")).unwrap(),
            [".at[1]", ".at.y"]
        );
        assert_eq!(brp_paths(&mut v, Some("p.q")).unwrap(), [".p.q"]);
        assert_eq!(brp_paths(&mut v, None).unwrap(), [""]);
    }

    #[test]
    fn keeping_in_a_lost_session() {
        let dir = std::env::temp_dir().join(format!("oxeon-lost-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("level.scn.ron");
        let text = r#"(resources: {}, entities: {0: (components: {"oxeon_editor_companion::StableId": ("a"), "x::C": (1)})})"#;
        std::fs::write(&file, text).unwrap();
        let mut editor = Editor::new();
        editor.sessions.push(Attached {
            session: Session {
                id: 1,
                address: "127.0.0.1:1".to_owned(),
                bevy: "0.20".to_owned(),
                read_only: false,
                state: SessionState::Lost,
                scene: Some(file.display().to_string()),
            },
            client: Client::new("127.0.0.1:1".parse().unwrap(), "token".to_owned()),
            _port: editor.ports.hold_session(1).unwrap(),
        });
        editor.log.push(LogEntry {
            n: 1,
            kind: EditKind::Set,
            session: 1,
            entity: Some(0),
            id: Some("a".to_owned()),
            component: Some("x::C".to_owned()),
            resource: None,
            field: None,
            old: json!(1),
            new: json!(2),
            state: EditState::Applied,
            warning: None,
            kept: false,
        });
        assert_eq!(editor.keep(1).unwrap_err().code, "lost");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
        assert!(!editor.log[0].kept);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
