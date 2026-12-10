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
mod line;

use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;

pub use api::*;
use brp::{BrpFailure, Client};
/// `session.timing`'s answer.
pub use oxeon_editor_protocol::Timing;
use oxeon_editor_protocol::{
    HELLO_METHOD, HIDDEN_CODE, Hello, PROTOCOL, READ_ONLY_CODE, STABLE_ID_TYPE_PATH, TIMING_METHOD,
};
use serde_json::{Value, json};

/// A command's code: the editor, and one JSON value per argument typed.
pub type Handler = Box<HandlerFn>;

type HandlerFn = dyn Fn(&mut Editor, Vec<Value>) -> Result<Value, ApiError> + Send + Sync;

struct Command {
    spec: CommandSpec,
    handler: Arc<HandlerFn>,
}

struct Attached {
    session: Session,
    client: Client,
}

/// The editor: its sessions and its commands.
pub struct Editor {
    /// Oldest first.
    sessions: Vec<Attached>,
    next_session: SessionId,
    commands: BTreeMap<String, Command>,
}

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
        };
        core_commands(&mut editor);
        editor
    }

    // Sessions

    /// `session.attach`: attaches to the game whose companion listens on
    /// `address`, with its token.
    pub fn attach(&mut self, address: &str, token: &str) -> Result<Session, ApiError> {
        let addr = loopback(address)?;
        let client = Client::new(addr, token.to_owned());
        let hello = client
            .call(HELLO_METHOD, Value::Null)
            .map_err(|f| match f {
                BrpFailure::Refused => ApiError::new("refused", "the game refused the token"),
                BrpFailure::Unreachable(e) => ApiError::new("unreachable", format!("{addr}: {e}")),
                // The companion answers 403 to a request whose `Host` isn't
                // its own address: another server, or the wrong port.
                BrpFailure::Http(e) if e == "HTTP 403" => ApiError::new(
                    "incompatible",
                    format!(
                        "{addr} refused the request (HTTP 403): the address may not be the companion's; check the game's port"
                    ),
                ),
                BrpFailure::Http(e) | BrpFailure::Rpc { message: e, .. } => ApiError::new(
                    "incompatible",
                    format!("{addr} isn't a game with the Oxeon editor's companion: {e}"),
                ),
            })?;
        let hello: Hello = serde_json::from_value(hello)
            .map_err(|e| ApiError::new("incompatible", format!("oxeon.hello: {e}")))?;
        if hello.protocol != PROTOCOL || !bevy::SUPPORTED.contains(&hello.bevy.as_str()) {
            return Err(ApiError::new(
                "incompatible",
                format!(
                    "the game's companion speaks protocol {} with Bevy {}; this editor, protocol {PROTOCOL} with Bevy {}",
                    hello.protocol,
                    hello.bevy,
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
        };
        self.next_session += 1;
        self.sessions.push(Attached {
            session: session.clone(),
            client,
        });
        Ok(session)
    }

    /// `session.detach`: the game keeps running, unchanged.
    pub fn detach(&mut self, session: SessionId) -> Result<(), ApiError> {
        let index = self.index(session)?;
        self.sessions.remove(index);
        Ok(())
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

    /// Calls a BRP method on a session's game. A game that doesn't answer
    /// makes the session `lost`.
    fn brp(&mut self, index: usize, method: &str, params: Value) -> Result<Value, ApiError> {
        let attached = &mut self.sessions[index];
        if attached.session.state == SessionState::Lost {
            return Err(lost(&attached.session));
        }
        attached.client.call(method, params).map_err(|f| match f {
            BrpFailure::Unreachable(_) => {
                attached.session.state = SessionState::Lost;
                lost(&attached.session)
            }
            BrpFailure::Refused => ApiError::new("refused", "the game refused the token"),
            BrpFailure::Rpc { code, message } if code == bevy::ENTITY_NOT_FOUND => {
                ApiError::new("no_entity", message)
            }
            BrpFailure::Rpc { code, message } if code == i64::from(HIDDEN_CODE) => {
                ApiError::new("hidden", message)
            }
            BrpFailure::Rpc { code, message } if code == i64::from(READ_ONLY_CODE) => {
                ApiError::new("read_only", message)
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
        let skipped = match read["errors"].take() {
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
            id,
            components,
            skipped,
        })
    }

    // Commands

    /// Registers a command. Its name must be `namespace.name`, and new.
    pub fn register(&mut self, spec: CommandSpec, handler: Handler) -> Result<(), ApiError> {
        if !line::valid_name(&spec.name) {
            return Err(ApiError::new(
                "bad_name",
                format!(
                    "`{}` isn't `namespace.name` (lowercase letters, digits and `_`)",
                    spec.name
                ),
            ));
        }
        if self.commands.contains_key(&spec.name) {
            return Err(ApiError::new(
                "taken",
                format!("`{}` is registered already", spec.name),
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
        self.commands.insert(
            spec.name.clone(),
            Command {
                spec,
                handler: Arc::from(handler),
            },
        );
        Ok(())
    }

    /// `command.list`, sorted by name.
    pub fn commands(&self) -> Vec<CommandSpec> {
        self.commands.values().map(|c| c.spec.clone()).collect()
    }

    /// A command's full name, from its full or short name.
    fn command_name(&self, name: &str) -> Result<String, ApiError> {
        if self.commands.contains_key(name) {
            return Ok(name.to_owned());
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
        let words = line::words(line)?;
        let Some((name, typed)) = words.split_first() else {
            return Ok(Value::Null);
        };
        let name = self.command_name(name)?;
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
        Ok(match call {
            Call::SessionAttach { address, token } => to_json(self.attach(&address, &token)?),
            Call::SessionDetach { session } => {
                self.detach(session)?;
                json!({})
            }
            Call::SessionList => to_json(self.sessions()),
            Call::SessionTiming { session } => to_json(self.timing(session)?),
            Call::WorldGet {
                session,
                entity,
                components,
            } => to_json(self.get(session, &entity, components)?),
            Call::CommandList => to_json(self.commands()),
            Call::CommandRun { line } => self.run_line(&line)?,
        })
    }
}

fn to_json(value: impl serde::Serialize) -> Value {
    serde_json::to_value(value).expect("API values serialize")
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

/// Level 0's core commands (`docs/editor/API.md`).
fn core_commands(editor: &mut Editor) {
    let command = |name: &str, summary: &str, args: Vec<ArgSpec>| CommandSpec {
        name: format!("core.{name}"),
        summary: summary.to_owned(),
        args,
    };
    let core: [(CommandSpec, Handler); 6] = [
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
        editor
            .register(spec, handler)
            .expect("the core's commands are valid");
    }
}
