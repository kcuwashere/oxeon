//! The game-side piece of the Oxeon editor (`docs/editor/API.md`, "The
//! companion").
//!
//! Add [`OxeonEditorCompanion`] to a game, and not Bevy's
//! `RemoteHttpPlugin`: the companion adds Bevy's `RemotePlugin` (BRP) and
//! serves it itself, on `127.0.0.1` only, refusing every request not signed
//! with the game's token (which is never sent; it signs its answers too), with a `Host` that isn't the companion's own loopback
//! address, or with an `Origin` (a web page's request). It adds five
//! methods, `oxeon.hello`, `oxeon.timing` (the game's time per frame),
//! `oxeon.to_ron` and `oxeon.from_ron` (a value between BRP's JSON and the
//! RON of the game's scene files, for the editor to keep edits in one), and
//! `oxeon.despawn_unlinked` (a despawn refused while entities are linked to
//! the entity, for reverting the editor's spawns), and
//! two components: [`StableId`], and [`Internal`], which it puts on Bevy's
//! observers and registered systems for the editor to leave them out of
//! its lists. The game can limit what the editor does
//! ([`OxeonEditorCompanion::read_only`], [`OxeonEditorCompanion::hide_component`]).
//! It is off in release builds unless
//! [`OxeonEditorCompanion::in_release_builds`] says otherwise.
//!
//! It stays tiny on purpose: everything else the editor does is on the
//! editor's side, so each Bevy version costs one small crate.

mod access;
mod server;

use std::any::TypeId;
use std::net::{Ipv4Addr, SocketAddr, TcpListener};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use bevy_app::{App, Plugin, Startup};
use bevy_asset::{
    AssetId, AssetPath, AssetServer, EphemeralHandleBehavior, HandleDeserializeProcessor,
    HandleSerializeProcessor, LoadFromPath, ReflectHandle, UntypedHandle,
};
use bevy_ecs::prelude::*;
use bevy_ecs::reflect::AppTypeRegistry;
use bevy_ecs::reflect::ReflectComponent;
use bevy_ecs::resource::IsResource;
use bevy_ecs::system::SystemIdMarker;
use bevy_reflect::serde::{
    ReflectSerializerProcessor, TypedReflectDeserializer, TypedReflectSerializer,
};
use bevy_reflect::{PartialReflect, Reflect, TypePath, TypeRegistration, TypeRegistry};
use bevy_remote::builtin_methods::{
    self, BRP_INSERT_COMPONENTS_METHOD, BRP_MUTATE_COMPONENTS_METHOD, BRP_MUTATE_RESOURCE_METHOD,
    BRP_REPARENT_ENTITIES_METHOD, BRP_SPAWN_ENTITY_METHOD,
};
use bevy_remote::error_codes::INVALID_PARAMS;
use bevy_remote::{
    BrpError, BrpResult, BrpSender, RemoteLast, RemoteMethodSystemId, RemoteMethods, RemotePlugin,
    RemoteSystems,
};
use oxeon_editor_protocol::{
    DEFAULT_PORT, DESPAWN_UNLINKED_METHOD, FROM_RON_METHOD, HELLO_METHOD, Hello, IMMUTABLE_CODE,
    LINKED_CODE, MAX_TOKEN_LEN, PORT_ENV, PROTOCOL, TIMING_METHOD, TO_RON_METHOD, TOKEN_ENV,
    Timing, is_token,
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

/// Marks Bevy's own entities that are no part of the game's world: its
/// observers (`Observer`) and registered systems (`SystemIdMarker`), which
/// Bevy keeps as entities. The companion puts it on each of them every
/// frame, before BRP answers requests ([`mark_internal`]), so the editor
/// can leave them out of `world.entities` with BRP's `without` filter:
/// Bevy's own markers aren't `Reflect`, and BRP can only filter by a type
/// the registry has.
///
/// It is registered without `ReflectComponent` on purpose: BRP can filter
/// by it, but not insert or read it (as data, a query gets no value for
/// it), so the editor can't hide one of the game's own entities with it.
/// A writing method naming it (insert, spawn, remove) is refused before it
/// reaches BRP: inserting a type without `ReflectComponent` panics Bevy.
#[derive(Component, Reflect, Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Internal;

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

    /// The token the editor must sign its requests with: [`MIN_TOKEN_LEN`] to
    /// [`MAX_TOKEN_LEN`] printable ASCII characters without spaces. Without one, it is `OXEON_EDITOR_TOKEN`, or a random one,
    /// printed once on stderr; another one is refused for a random one.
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
            Some(token) if token.len() >= MIN_TOKEN_LEN && is_token(&token) => token,
            given => {
                if let Some(given) = given.filter(|t| !t.is_empty()) {
                    report_error(&if is_token(&given) {
                        format!(
                            "the Oxeon editor's token is shorter than {MIN_TOKEN_LEN} characters; using a random one"
                        )
                    } else {
                        // The editor sends it in a header as it is.
                        format!(
                            "the Oxeon editor's token isn't {MIN_TOKEN_LEN} to {MAX_TOKEN_LEN} printable ASCII characters without spaces; using a random one"
                        )
                    });
                }
                match random_token() {
                    Some(token) => {
                        // Printed only, never logged: a log may be kept
                        // in a file or sent elsewhere.
                        eprintln!("Oxeon editor token: {token}");
                        bevy_log::info!("Oxeon editor token: a random one, printed on stderr");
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
        .register_type::<Internal>()
        .init_resource::<FrameTimer>()
        .add_systems(Startup, start_server)
        .add_systems(
            RemoteLast,
            (
                frame_start.before(RemoteSystems::ProcessRequests),
                mark_internal.before(RemoteSystems::ProcessRequests),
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
        let despawn_unlinked = world.register_system(despawn_unlinked);
        let mutate_components = world.register_system(mutate_components);
        let mutate_resources = world.register_system(mutate_resources);
        let spawn_entity = world.register_system(spawn_entity);
        let insert_components = world.register_system(insert_components);
        let reparent_entities = world.register_system(reparent_entities);
        let mut methods = world.resource_mut::<RemoteMethods>();
        // BRP's own methods, checked first: these replace its entries.
        for (method, system) in [
            (BRP_MUTATE_COMPONENTS_METHOD, mutate_components),
            (BRP_MUTATE_RESOURCE_METHOD, mutate_resources),
            (BRP_SPAWN_ENTITY_METHOD, spawn_entity),
            (BRP_INSERT_COMPONENTS_METHOD, insert_components),
            (BRP_REPARENT_ENTITIES_METHOD, reparent_entities),
        ] {
            methods.insert(method, RemoteMethodSystemId::Instant(system));
        }
        methods.insert(HELLO_METHOD, RemoteMethodSystemId::Instant(hello));
        methods.insert(TIMING_METHOD, RemoteMethodSystemId::Instant(timing));
        methods.insert(TO_RON_METHOD, RemoteMethodSystemId::Instant(to_ron));
        methods.insert(FROM_RON_METHOD, RemoteMethodSystemId::Instant(from_ron));
        methods.insert(
            DESPAWN_UNLINKED_METHOD,
            RemoteMethodSystemId::Instant(despawn_unlinked),
        );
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

/// Bevy's observers and registered systems without [`Internal`].
type Unmarked = (
    Or<(With<Observer>, With<SystemIdMarker>)>,
    Without<Internal>,
);

/// Puts [`Internal`] on the observers and registered systems that don't
/// have it yet: those spawned since the last frame. In `RemoteLast`, the frame's last schedule, right before BRP
/// answers, so every request sees them marked. Once they all are, the
/// query matches no archetype: it costs next to nothing a frame.
fn mark_internal(mut commands: Commands, unmarked: Query<Entity, Unmarked>) {
    for entity in &unmarked {
        // `try_insert`: an observer despawned meanwhile is no error.
        commands.entity(entity).try_insert(Internal);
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

/// `oxeon.to_ron`: a value in the RON of the game's scene files
/// (`bevy_world_serialization`'s own style: two-space indents). The value
/// is `value`, as BRP's JSON, or the live component `type_path` of
/// `entity`. Handles are written as Bevy's scene writer writes them: by
/// asset path (`Path("ship.png")`); one with no path is refused.
fn to_ron(In(params): In<Option<Value>>, world: &World) -> BrpResult {
    let registry = world.resource::<AppTypeRegistry>().read();
    let entity = params.as_ref().and_then(|p| p.get("entity"));
    let field = if entity.is_some() { "entity" } else { "value" };
    let (registration, value) = translation(&registry, params.as_ref(), field)?;
    let owned;
    let reflected: &dyn PartialReflect = match entity {
        Some(bits) => live(world, registration, bits)?,
        None => {
            let mut assets = LiveAssets::new(world);
            owned = TypedReflectDeserializer::with_processor(
                registration,
                &registry,
                &mut HandleDeserializeProcessor {
                    load_from_path: &mut assets,
                },
            )
            .deserialize(value)
            .map_err(|e| {
                invalid(format!(
                    "the value isn't a `{}`: {e}",
                    type_path(registration)
                ))
            })?;
            assets.check()?;
            owned.as_partial_reflect()
        }
    };
    let config = ron::ser::PrettyConfig::default()
        .indentor("  ".to_owned())
        .new_line("\n".to_owned());
    ron::ser::to_string_pretty(
        &TypedReflectSerializer::with_processor(reflected, &registry, &Handles),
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

/// `oxeon.from_ron`: a value, as a scene file's RON, in BRP's JSON. A
/// handle is written as its reference, `{ "Path": "ship.png" }`.
fn from_ron(In(params): In<Option<Value>>, world: &World) -> BrpResult {
    let registry = world.resource::<AppTypeRegistry>().read();
    let (registration, text) = translation(&registry, params.as_ref(), "ron")?;
    let text = text
        .as_str()
        .ok_or_else(|| invalid("`ron` must be a string".to_owned()))?;
    let mut deserializer = ron::de::Deserializer::from_str(text)
        .map_err(|e| invalid(format!("the RON doesn't parse: {e}")))?;
    let mut assets = LiveAssets::new(world);
    let reflected = TypedReflectDeserializer::with_processor(
        registration,
        &registry,
        &mut HandleDeserializeProcessor {
            load_from_path: &mut assets,
        },
    )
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
    assets.check()?;
    serde_json::to_value(TypedReflectSerializer::with_processor(
        reflected.as_partial_reflect(),
        &registry,
        &Handles,
    ))
    .map_err(|e| {
        invalid(format!(
            "`{}` can't be written as JSON: {e}",
            type_path(registration)
        ))
    })
}

/// `oxeon.despawn_unlinked`: despawns the entity `{ entity }` unless it
/// has a relationship target that despawns its sources with it
/// (`linked_spawn`, as `Children`), reflected or not. Bevy removes an empty
/// target, so one present has sources. One exclusive system: nothing
/// changes the entity between the check and the despawn. The read-only
/// check is the server's, as for every writing method; the type names
/// nothing, so no hidden type can be named.
fn despawn_unlinked(In(params): In<Option<Value>>, world: &mut World) -> BrpResult {
    let entity = params
        .as_ref()
        .and_then(|p| p.get("entity"))
        .and_then(Value::as_u64)
        .and_then(Entity::try_from_bits)
        .ok_or_else(|| invalid("`entity` must be an entity's bits".to_owned()))?;
    let found = world.get_entity(entity).map_err(|e| BrpError {
        code: bevy_remote::error_codes::ENTITY_NOT_FOUND,
        message: e.to_string(),
        data: None,
    })?;
    let components = world.components();
    let linked = found.archetype().components().iter().any(|&id| {
        components
            .get_info(id)
            .and_then(|info| info.relationship_accessor())
            .is_some_and(|accessor| {
                matches!(
                    accessor,
                    bevy_ecs::relationship::RelationshipAccessor::RelationshipTarget { .. }
                ) && accessor.linked_spawn()
            })
    });
    if linked {
        return Err(BrpError {
            code: LINKED_CODE,
            message: format!(
                "{entity} has children or other entities linked to it, which despawning it would take along"
            ),
            data: None,
        });
    }
    world.despawn(entity);
    Ok(Value::Null)
}

/// BRP's `world.mutate_components`, refused for an immutable component
/// and for an entity that is gone: BRP's `entity_mut` would panic on one.
fn mutate_components(In(params): In<Option<Value>>, world: &mut World) -> BrpResult {
    if let Some(entity) = params
        .as_ref()
        .and_then(|p| p.get("entity"))
        .and_then(Value::as_u64)
        .and_then(Entity::try_from_bits)
    {
        found(world, entity)?;
    }
    mutable(world, params.as_ref(), "component")?;
    builtin_methods::process_remote_mutate_components_request(In(params), world)
}

/// BRP's entity-not-found error unless `entity` is in the world.
fn found(world: &World, entity: Entity) -> Result<EntityRef<'_>, BrpError> {
    world
        .get_entity(entity)
        .map_err(|_| BrpError::entity_not_found(entity))
}

/// BRP's `world.mutate_resources`, refused for an immutable resource.
fn mutate_resources(In(params): In<Option<Value>>, world: &mut World) -> BrpResult {
    mutable(world, params.as_ref(), "resource")?;
    builtin_methods::process_remote_mutate_resources_request(In(params), world)
}

/// Refuses ([`IMMUTABLE_CODE`]) a change in place of the immutable
/// component or resource `params` names at `key`: Bevy's
/// `ReflectComponent::reflect_mut` panics on one (`ChildOf` in Bevy 0.20),
/// which would end the game. A type the world doesn't know is left to
/// BRP's own error.
fn mutable(world: &World, params: Option<&Value>, key: &str) -> Result<(), BrpError> {
    let Some(path) = params.and_then(|p| p.get(key)).and_then(Value::as_str) else {
        return Ok(());
    };
    let registry = world.resource::<AppTypeRegistry>().read();
    let Some(registration) = registry.get_with_type_path(path) else {
        return Ok(());
    };
    let components = world.components();
    let immutable = components
        .get_id(registration.type_id())
        .and_then(|id| components.get_info(id))
        .is_some_and(|info| !info.mutable());
    if immutable {
        return Err(BrpError {
            code: IMMUTABLE_CODE,
            message: format!("`{path}` is immutable: it can't be changed in place"),
            data: None,
        });
    }
    Ok(())
}

/// BRP's `world.spawn_entity`, refused for a relationship naming a
/// hidden entity.
fn spawn_entity(In(params): In<Option<Value>>, world: &mut World) -> BrpResult {
    shown_targets(world, params.as_ref())?;

    builtin_methods::process_remote_spawn_entity_request(In(params), world)
}

/// BRP's `world.insert_components`, refused for a relationship naming a
/// hidden entity.
fn insert_components(In(params): In<Option<Value>>, world: &mut World) -> BrpResult {
    shown_targets(world, params.as_ref())?;

    builtin_methods::process_remote_insert_components_request(In(params), world)
}

/// BRP's `world.reparent_entities`, refused for a hidden parent or child,
/// and for a child that is gone: Bevy's `add_child` would panic on one
/// (BRP checks only the parent).
fn reparent_entities(In(params): In<Option<Value>>, world: &mut World) -> BrpResult {
    let entity = |value: &Value| value.as_u64().and_then(Entity::try_from_bits);
    let parent = params
        .as_ref()
        .and_then(|p| p.get("parent"))
        .and_then(entity);
    if let Some(parent) = parent
        && hidden(world, parent)
    {
        return Err(invalid(format!(
            "{parent} is one of Bevy's own entities, no part of the game's world: it can't be a parent"
        )));
    }
    let children = params
        .as_ref()
        .and_then(|p| p.get("entities"))
        .and_then(Value::as_array);
    for child in children.into_iter().flatten().filter_map(entity) {
        let child = found(world, child)?;
        if is_hidden(child) {
            return Err(invalid(format!(
                "{} is one of Bevy's own entities, no part of the game's world: it can't be reparented",
                child.id()
            )));
        }
    }
    builtin_methods::process_remote_reparent_entities_request(In(params), world)
}

/// Refuses a component in a request's `components` whose value names an
/// entity no part of the game's world: for a relationship (`ChildOf` or
/// any other) Bevy would write its target (`Children`, ...) onto it.
/// Every component is checked, not only those whose
/// `relationship_accessor` says relationship: Bevy gives one only once
/// both sides are registered, so a relationship's first use would pass,
/// and the editor can't see those entities to name them anyway. A value
/// that doesn't read is left to BRP's own error.
fn shown_targets(world: &World, params: Option<&Value>) -> Result<(), BrpError> {
    let Some(components) = params
        .and_then(|p| p.get("components"))
        .and_then(Value::as_object)
    else {
        return Ok(());
    };
    let registry = world.resource::<AppTypeRegistry>().read();
    for (path, value) in components {
        let Some(registration) = registry.get_with_type_path(path) else {
            continue;
        };
        let Ok(read) = TypedReflectDeserializer::new(registration, &registry).deserialize(value)
        else {
            continue;
        };
        let mut named = Vec::new();
        entities_in(read.as_ref(), &mut named);
        if let Some(target) = named.into_iter().find(|&e| hidden(world, e)) {
            return Err(invalid(format!(
                "{target} is one of Bevy's own entities, no part of the game's world: `{path}` can't name it (it can't be a parent)"
            )));
        }
    }
    Ok(())
}

/// The entities in a reflected value, at any depth.
fn entities_in(value: &dyn PartialReflect, out: &mut Vec<Entity>) {
    use bevy_reflect::ReflectRef;
    if let Some(entity) = value.try_downcast_ref::<Entity>() {
        out.push(*entity);
        return;
    }
    match value.reflect_ref() {
        ReflectRef::Struct(s) => s.iter_fields().for_each(|(_, f)| entities_in(f, out)),
        ReflectRef::TupleStruct(s) => s.iter_fields().for_each(|f| entities_in(f, out)),
        ReflectRef::Tuple(s) => s.iter_fields().for_each(|f| entities_in(f, out)),
        ReflectRef::List(s) => s.iter().for_each(|f| entities_in(f, out)),
        ReflectRef::Array(s) => s.iter().for_each(|f| entities_in(f, out)),
        ReflectRef::Enum(s) => s.iter_fields().for_each(|f| entities_in(f.value(), out)),
        ReflectRef::Map(s) => s.iter().for_each(|(k, v)| {
            entities_in(k, out);
            entities_in(v, out);
        }),
        ReflectRef::Set(s) => s.iter().for_each(|f| entities_in(f, out)),
        // Opaque values (`reflect(opaque)`, other than `Entity`) aren't
        // looked into: reflection shows nothing inside them. Bevy's own
        // entity collections aren't opaque; only a game's own type can
        // hide an entity this way.
        _ => {}
    }
}

/// Whether `entity` is no part of the game's world: one of Bevy's resource
/// entities (`IsResource`) or an entity the companion marks [`Internal`].
/// An entity that is gone isn't (BRP answers for it).
fn hidden(world: &World, entity: Entity) -> bool {
    world.get_entity(entity).is_ok_and(is_hidden)
}

fn is_hidden(entity: EntityRef) -> bool {
    entity.contains::<Internal>() || entity.contains::<IsResource>()
}

/// The live component `registration` of the entity `bits`.
fn live<'w>(
    world: &'w World,
    registration: &TypeRegistration,
    bits: &Value,
) -> Result<&'w dyn PartialReflect, BrpError> {
    let entity = bits
        .as_u64()
        .and_then(Entity::try_from_bits)
        .ok_or_else(|| invalid("`entity` must be an entity's bits".to_owned()))?;
    let entity = world.get_entity(entity).map_err(|e| BrpError {
        code: bevy_remote::error_codes::ENTITY_NOT_FOUND,
        message: e.to_string(),
        data: None,
    })?;
    let component = registration.data::<ReflectComponent>().ok_or_else(|| {
        invalid(format!(
            "`{}` isn't registered as a component",
            type_path(registration)
        ))
    })?;
    component
        .reflect(entity)
        .map(|c| c.as_partial_reflect())
        .ok_or_else(|| {
            invalid(format!(
                "{} has no `{}`",
                entity.id(),
                type_path(registration)
            ))
        })
}

/// Bevy's handle writer, refusing a handle with no asset path (an asset
/// the game made at run time), which Bevy's would write as the default
/// handle: the next run would have a different asset.
struct Handles;

impl ReflectSerializerProcessor for Handles {
    fn try_serialize<S: serde::Serializer>(
        &self,
        value: &dyn PartialReflect,
        registry: &TypeRegistry,
        serializer: S,
    ) -> Result<Result<S::Ok, S>, S::Error> {
        let handle = value.try_as_reflect().and_then(|value| {
            let reflect = registry.get(value.type_id())?.data::<ReflectHandle>()?;
            Some((reflect, reflect.downcast_handle_untyped(value.as_any())?))
        });
        if let Some((reflect, handle @ UntypedHandle::Strong(_))) = &handle
            && handle.path().is_none()
        {
            let asset = registry
                .get(reflect.asset_type_id())
                .map_or("an asset", |r| r.type_info().type_path());
            return Err(serde::ser::Error::custom(format!(
                "it holds a handle to a `{asset}` the game made at run time, which has no asset path: a scene file can only name an asset loaded from a path"
            )));
        }
        HandleSerializeProcessor {
            ephemeral_handle_behavior: EphemeralHandleBehavior::Error,
        }
        .try_serialize(value, registry, serializer)
    }
}

/// Handles by path to the assets the game has: a translation reads, so it
/// starts no load. A path the game hasn't is an error once the value is
/// read ([`LiveAssets::check`]): the deserializer can't return one.
struct LiveAssets<'w> {
    server: Option<&'w AssetServer>,
    missing: Option<AssetPath<'static>>,
}

impl<'w> LiveAssets<'w> {
    fn new(world: &'w World) -> Self {
        LiveAssets {
            server: world.get_resource::<AssetServer>(),
            missing: None,
        }
    }

    fn check(self) -> Result<(), BrpError> {
        match self.missing {
            None => Ok(()),
            Some(path) => Err(invalid(format!(
                "the asset `{path}` isn't loaded in the game: a handle is translated only to an asset the game has"
            ))),
        }
    }
}

impl LoadFromPath for LiveAssets<'_> {
    fn load_from_path_erased(
        &mut self,
        type_id: TypeId,
        path: AssetPath<'static>,
    ) -> UntypedHandle {
        let handle = self
            .server
            .and_then(|server| server.get_path_and_type_id_handle(&path, type_id));
        handle.unwrap_or_else(|| {
            self.missing.get_or_insert(path);
            UntypedHandle::Uuid {
                type_id,
                uuid: AssetId::<()>::DEFAULT_UUID,
            }
        })
    }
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
