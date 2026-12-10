//! The game-side piece of the Oxeon editor (`docs/editor/API.md`, "The
//! companion").
//!
//! Add [`OxeonEditorCompanion`] to a game, and not Bevy's
//! `RemoteHttpPlugin`: the companion adds Bevy's `RemotePlugin` (BRP) and
//! serves it itself, on `127.0.0.1` only, refusing every request without the
//! game's token, with a `Host` that isn't the companion's own loopback
//! address, or with an `Origin` (a web page's request). It adds four
//! methods, `oxeon.hello`, `oxeon.timing` (the game's time per frame), and
//! `oxeon.to_ron` and `oxeon.from_ron` (a value between BRP's JSON and the
//! RON of the game's scene files, for the editor to keep edits in one), and
//! one component, [`StableId`]. The game can limit what the editor does
//! ([`OxeonEditorCompanion::read_only`], [`OxeonEditorCompanion::hide_component`]).
//! It is off in release builds unless
//! [`OxeonEditorCompanion::in_release_builds`] says otherwise.
//!
//! It stays tiny on purpose: everything else the editor does is on the
//! editor's side, so each Bevy version costs one small crate.

mod access;
mod server;

use std::net::{Ipv4Addr, SocketAddr, TcpListener};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use bevy_app::{App, Plugin, Startup};
use bevy_ecs::prelude::*;
use bevy_ecs::reflect::AppTypeRegistry;
use bevy_reflect::serde::{TypedReflectDeserializer, TypedReflectSerializer};
use bevy_reflect::{Reflect, TypePath, TypeRegistration, TypeRegistry};
use bevy_remote::error_codes::INVALID_PARAMS;
use bevy_remote::{
    BrpError, BrpResult, BrpSender, RemoteLast, RemoteMethodSystemId, RemoteMethods, RemotePlugin,
    RemoteSystems,
};
use oxeon_editor_protocol::{
    DEFAULT_PORT, FROM_RON_METHOD, HELLO_METHOD, Hello, PORT_ENV, PROTOCOL, TIMING_METHOD,
    TO_RON_METHOD, TOKEN_ENV, Timing,
};
use serde::de::DeserializeSeed;
use serde_json::Value;

/// The Bevy version this companion is built for, as `oxeon.hello` reports it.
const BEVY: &str = "0.20";
/// The shortest token the companion takes: shorter ones are guessable.
pub const MIN_TOKEN_LEN: usize = 16;

/// An entity's id that stays the same from run to run: the editor's scene
/// file gives one to each entity it owns.
///
/// Its type path (`oxeon_editor_companion::StableId`) is its Rust path on
/// purpose: BRP lists an entity's components by Rust type name, and reads
/// them by type path, so a type whose two differ can be listed but not read.
#[derive(Component, Reflect, Debug, Clone, PartialEq, Eq, Hash)]
#[reflect(Component)]
pub struct StableId(pub String);

/// The address the companion listens on, once it does (a resource).
#[derive(Resource, Debug, Clone, Copy)]
pub struct CompanionAddress(pub SocketAddr);

/// The companion plugin. See the crate's docs.
#[derive(Debug, Clone, Default)]
pub struct OxeonEditorCompanion {
    port: Option<u16>,
    token: Option<String>,
    in_release: bool,
    limits: server::Limits,
    access: access::Access,
}

impl OxeonEditorCompanion {
    /// The port on `127.0.0.1` to listen on (0 for any free one, then read
    /// [`CompanionAddress`]). Without one, it is `OXEON_EDITOR_PORT`, or
    /// 15702.
    pub fn with_port(mut self, port: u16) -> Self {
        self.port = Some(port);
        self
    }

    /// The token the editor must send, at least [`MIN_TOKEN_LEN`]
    /// characters. Without one, it is `OXEON_EDITOR_TOKEN`, or a random one,
    /// printed once; a shorter one is refused for a random one.
    pub fn with_token(mut self, token: impl Into<String>) -> Self {
        self.token = Some(token.into());
        self
    }

    /// How long a client may take to send its whole request (10 s by
    /// default), however slowly it sends it.
    pub fn with_request_timeout(mut self, timeout: Duration) -> Self {
        self.limits.request = timeout;
        self
    }

    /// How long the game may take to answer a request (10 s by default):
    /// BRP answers between two frames, so a game that stops running its
    /// schedule (a breakpoint, a long load) gets an error instead.
    pub fn with_answer_timeout(mut self, timeout: Duration) -> Self {
        self.limits.answer = timeout;
        self
    }

    /// Refuses every request that would change the game: only reading
    /// methods are served (`docs/editor/API.md`, "Access limits").
    pub fn read_only(mut self) -> Self {
        self.access.read_only = true;
        self
    }

    /// Hides a component from the editor: a request naming it is refused,
    /// and it is left out of the answers that list components (under its
    /// type path and under its Rust type name, which `world.list_components`
    /// gives for an entity).
    ///
    /// A limit: `registry.schema` still names a hidden type inside other
    /// types' `$ref` and `typePath` strings (a field of that type, say), as
    /// names and structure, never values.
    pub fn hide_component<C: Component + TypePath>(self) -> Self {
        self.hide_type_path(C::type_path())
    }

    /// Hides a resource from the editor, as [`Self::hide_component`] does a
    /// component.
    pub fn hide_resource<R: Resource + TypePath>(self) -> Self {
        self.hide_type_path(R::type_path())
    }

    /// Hides the component or resource of this full type path (for a type
    /// the game can't name). A path no registered type has is warned about
    /// at startup.
    pub fn hide_type_path(mut self, path: impl Into<String>) -> Self {
        self.access.hidden.insert(path.into());
        self
    }

    /// Runs in release builds too (it is off in them by default).
    pub fn in_release_builds(mut self) -> Self {
        self.in_release = true;
        self
    }
}

/// The listener, from `build` to the system that starts serving once BRP's
/// mailbox exists.
#[derive(Resource)]
struct PendingServer(Mutex<Option<(TcpListener, String, server::Limits, access::Access)>>);

impl Plugin for OxeonEditorCompanion {
    fn build(&self, app: &mut App) {
        app.register_type::<StableId>();
        if cfg!(not(debug_assertions)) && !self.in_release {
            bevy_log::warn!(
                "the Oxeon editor's companion is off in release builds (see `in_release_builds`)"
            );
            return;
        }
        let given = self.token.clone().or_else(token_from_env);
        let token = match given {
            Some(token) if token.chars().count() >= MIN_TOKEN_LEN => token,
            given => {
                if given.is_some_and(|t| !t.is_empty()) {
                    report_error(&format!(
                        "the Oxeon editor's token is shorter than {MIN_TOKEN_LEN} characters; using a random one"
                    ));
                }
                match random_token() {
                    Some(token) => {
                        // Printed as well as logged: a game without
                        // `LogPlugin` shows no log.
                        eprintln!("Oxeon editor token: {token}");
                        bevy_log::info!("Oxeon editor token: {token}");
                        token
                    }
                    None => {
                        report_error(&format!(
                            "the Oxeon editor's companion is off: no random source for its token; set {TOKEN_ENV}"
                        ));
                        return;
                    }
                }
            }
        };
        // A taken port leaves the game running without the companion: the
        // editor must never be why a game doesn't start.
        let (port, from_env) = match self.port {
            Some(port) => (port, false),
            None => port_from_env(),
        };
        let listener = match TcpListener::bind((Ipv4Addr::LOCALHOST, port)) {
            Ok(listener) => listener,
            Err(error) => {
                bevy_log::error!("the Oxeon editor's companion is off: 127.0.0.1:{port}: {error}");
                return;
            }
        };
        if let Ok(addr) = listener.local_addr() {
            if from_env {
                // Printed as well as logged, for an editor that looks for it
                // (the port may have been 0).
                eprintln!("Oxeon editor address: {addr}");
                bevy_log::info!("Oxeon editor address: {addr}");
            }
            app.insert_resource(CompanionAddress(addr));
        }
        if !app.is_plugin_added::<RemotePlugin>() {
            app.add_plugins(RemotePlugin::default());
        }
        let (limits, access) = (self.limits, self.access.clone());
        app.insert_resource(PendingServer(Mutex::new(Some((
            listener, token, limits, access,
        )))))
        .init_resource::<FrameTimer>()
        .add_systems(Startup, start_server)
        .add_systems(
            RemoteLast,
            (
                frame_start.before(RemoteSystems::ProcessRequests),
                frame_end.after(RemoteSystems::Cleanup),
            ),
        );
    }

    fn finish(&self, app: &mut App) {
        let world = app.world_mut();
        if !world.contains_resource::<PendingServer>() {
            return;
        }
        let read_only = self.access.read_only;
        let hello = world.register_system(move |In(_): In<Option<Value>>| -> BrpResult {
            Ok(serde_json::to_value(Hello {
                protocol: PROTOCOL,
                bevy: BEVY.to_owned(),
                read_only,
            })
            .expect("Hello serializes"))
        });
        let timing = world.register_system(timing);
        let to_ron = world.register_system(to_ron);
        let from_ron = world.register_system(from_ron);
        let mut methods = world.resource_mut::<RemoteMethods>();
        methods.insert(HELLO_METHOD, RemoteMethodSystemId::Instant(hello));
        methods.insert(TIMING_METHOD, RemoteMethodSystemId::Instant(timing));
        methods.insert(TO_RON_METHOD, RemoteMethodSystemId::Instant(to_ron));
        methods.insert(FROM_RON_METHOD, RemoteMethodSystemId::Instant(from_ron));
    }
}

/// An error the user must see, also without `LogPlugin`.
fn report_error(message: &str) {
    eprintln!("error: {message}");
    bevy_log::error!("{message}");
}

fn token_from_env() -> Option<String> {
    std::env::var(TOKEN_ENV).ok()
}

/// `OXEON_EDITOR_PORT`'s port (and whether it was set), or the default
/// one. An empty value is ignored, like an empty token.
fn port_from_env() -> (u16, bool) {
    match std::env::var(PORT_ENV) {
        Ok(text) if text.trim().is_empty() => (DEFAULT_PORT, false),
        Ok(text) => match text.trim().parse() {
            Ok(port) => (port, true),
            Err(_) => {
                report_error(&format!(
                    "{PORT_ENV} is a port, not `{text}`; using {DEFAULT_PORT}"
                ));
                (DEFAULT_PORT, false)
            }
        },
        Err(std::env::VarError::NotUnicode(_)) => {
            report_error(&format!(
                "{PORT_ENV} is not valid unicode; using {DEFAULT_PORT}"
            ));
            (DEFAULT_PORT, false)
        }
        Err(std::env::VarError::NotPresent) => (DEFAULT_PORT, false),
    }
}

/// 128 bits from the operating system's random source, in hex.
fn random_token() -> Option<String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).ok()?;
    Some(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// Adds the Rust type names of the hidden types to `access` (what
/// `world.list_components` lists), and warns of a path no type has.
fn resolve_hidden(access: &mut access::Access, world: &World, registry: &AppTypeRegistry) {
    let registry = registry.read();
    for path in access.hidden.clone() {
        let Some(registration) = registry.get_with_type_path(&path) else {
            report_error(&format!(
                "the Oxeon editor's companion hides `{path}`, but no registered type has that type path"
            ));
            continue;
        };
        let components = world.components();
        let id = registration.type_id();
        if let Some(info) = components.get_id(id).and_then(|i| components.get_info(i)) {
            access.hidden.insert(info.name().to_string());
        }
    }
}

fn start_server(
    world: &World,
    pending: Res<PendingServer>,
    sender: Res<BrpSender>,
    registry: Res<AppTypeRegistry>,
) {
    let Some((listener, token, limits, mut access)) =
        pending.0.lock().ok().and_then(|mut p| p.take())
    else {
        return;
    };
    resolve_hidden(&mut access, world, &registry);
    let sender = (*sender).clone();
    if let Err(error) = server::spawn(listener, token, limits, access, sender) {
        bevy_log::error!("the Oxeon editor's companion is off: {error}");
    }
}

/// The game's time per frame, measured in BRP's schedule (`RemoteLast`):
/// two clock reads a frame, whether or not anyone asks.
#[derive(Resource, Default)]
struct FrameTimer {
    /// When this frame's `RemoteLast` started.
    start: Option<Instant>,
    /// How long the last frame's `RemoteLast` took.
    remote: Duration,
    timing: Timing,
}

/// Starts a frame's measure, and completes the last frame's: from its
/// `RemoteLast`'s start to this one's.
fn frame_start(mut timer: ResMut<FrameTimer>) {
    let now = Instant::now();
    if let Some(start) = timer.start {
        let frame = micros(now.saturating_duration_since(start));
        let remote = micros(timer.remote);
        let timing = &mut timer.timing;
        timing.frames += 1;
        timing.frame_us = frame;
        timing.remote_us = remote;
        timing.frame_total_us = timing.frame_total_us.saturating_add(frame);
        timing.remote_total_us = timing.remote_total_us.saturating_add(remote);
    }
    timer.start = Some(now);
}

/// Ends the measure of BRP's share of the frame.
fn frame_end(mut timer: ResMut<FrameTimer>) {
    if let Some(start) = timer.start {
        timer.remote = start.elapsed();
    }
}

fn micros(duration: Duration) -> u64 {
    u64::try_from(duration.as_micros()).unwrap_or(u64::MAX)
}

/// `oxeon.timing`: the game's time per frame, as [`frame_start`] last
/// completed it.
fn timing(In(_): In<Option<Value>>, timer: Res<FrameTimer>) -> BrpResult {
    Ok(serde_json::to_value(timer.timing).expect("Timing serializes"))
}

/// `oxeon.to_ron`: a value, as BRP's JSON, in the RON of the game's scene
/// files (`bevy_world_serialization`'s own style: two-space indents).
fn to_ron(In(params): In<Option<Value>>, registry: Res<AppTypeRegistry>) -> BrpResult {
    let registry = registry.read();
    let (registration, value) = translation(&registry, params.as_ref(), "value")?;
    let reflected = TypedReflectDeserializer::new(registration, &registry)
        .deserialize(value)
        .map_err(|e| {
            invalid(format!(
                "the value isn't a `{}`: {e}",
                type_path(registration)
            ))
        })?;
    let config = ron::ser::PrettyConfig::default()
        .indentor("  ".to_owned())
        .new_line("\n".to_owned());
    ron::ser::to_string_pretty(
        &TypedReflectSerializer::new(reflected.as_partial_reflect(), &registry),
        config,
    )
    .map(Value::String)
    .map_err(|e| {
        invalid(format!(
            "`{}` can't be written as RON: {e}",
            type_path(registration)
        ))
    })
}

/// `oxeon.from_ron`: a value, as a scene file's RON, in BRP's JSON.
fn from_ron(In(params): In<Option<Value>>, registry: Res<AppTypeRegistry>) -> BrpResult {
    let registry = registry.read();
    let (registration, text) = translation(&registry, params.as_ref(), "ron")?;
    let text = text
        .as_str()
        .ok_or_else(|| invalid("`ron` must be a string".to_owned()))?;
    let mut deserializer = ron::de::Deserializer::from_str(text)
        .map_err(|e| invalid(format!("the RON doesn't parse: {e}")))?;
    let reflected = TypedReflectDeserializer::new(registration, &registry)
        .deserialize(&mut deserializer)
        .map_err(|e| {
            invalid(format!(
                "the RON isn't a `{}`: {e}",
                type_path(registration)
            ))
        })?;
    deserializer
        .end()
        .map_err(|e| invalid(format!("the RON goes on after the value: {e}")))?;
    serde_json::to_value(TypedReflectSerializer::new(
        reflected.as_partial_reflect(),
        &registry,
    ))
    .map_err(|e| {
        invalid(format!(
            "`{}` can't be written as JSON: {e}",
            type_path(registration)
        ))
    })
}

/// A translation's parameters: `type_path`, and the value's field.
fn translation<'a>(
    registry: &'a TypeRegistry,
    params: Option<&'a Value>,
    field: &str,
) -> Result<(&'a TypeRegistration, &'a Value), BrpError> {
    let path = params
        .and_then(|p| p.get("type_path"))
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("`type_path` must be a string".to_owned()))?;
    let value = params
        .and_then(|p| p.get(field))
        .ok_or_else(|| invalid(format!("`{field}` is missing")))?;
    let registration = registry
        .get_with_type_path(path)
        .ok_or_else(|| invalid(format!("`{path}` isn't registered for reflection")))?;
    Ok((registration, value))
}

fn type_path(registration: &TypeRegistration) -> &'static str {
    registration.type_info().type_path()
}

fn invalid(message: String) -> BrpError {
    BrpError {
        code: INVALID_PARAMS,
        message,
        data: None,
    }
}
