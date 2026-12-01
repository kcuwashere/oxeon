//! Oxeon: a Rust-like scripting language for modding Bevy games.
//!
//! Mods are `.ox` files loaded through Bevy's asset system, compiled to
//! WebAssembly and run sandboxed in Wasmtime. Their systems use Bevy's own
//! ECS: the game decides which components mods may see, and mod systems run
//! on the game's schedule.
//!
//! ```no_run
//! use bevy_app::{App, Startup, TaskPoolPlugin};
//! use bevy_asset::{AssetPlugin, AssetServer};
//! use bevy_ecs::prelude::*;
//! use bevy_reflect::Reflect;
//! use bevy_time::TimePlugin;
//! use oxeon::prelude::*;
//!
//! #[derive(Component, Reflect)]
//! #[reflect(Component)]
//! struct Health(f32);
//!
//! fn load_mods(mut commands: Commands, assets: Res<AssetServer>) {
//!     commands.spawn(OxeonMod(assets.load("mods/regen.ox")));
//! }
//!
//! App::new()
//!     .add_plugins((TaskPoolPlugin::default(), TimePlugin, AssetPlugin::default()))
//!     .add_plugins(OxeonPlugin::default())
//!     .expose_to_mods::<Health>()
//!     .add_systems(Startup, load_mods)
//!     .run();
//! ```
//!
//! A mod can then use `Health` like its own type:
//!
//! ```text
//! fn heal(time: Res<Time>, mut q: Query<&mut Health>) {
//!     for mut hp in &mut q {
//!         hp.0 += 1.0 * time.delta_secs();
//!     }
//! }
//!
//! pub fn plugin(app: &mut App) {
//!     app.add_systems(Update, heal);
//! }
//! ```
//!
//! **Status:** early development. Mod systems can use `Res`/`ResMut` of
//! exposed resources, `Commands` (spawn, insert, despawn),
//! `MessageReader`/`MessageWriter` (the game's messages and their own), and
//! `Query`s over exposed components and components the mod defines, with
//! `Entity` and `With`, `Without`, `Changed` and `Added` filters, and run in
//! `Startup` and `Update`. Fields must be numbers, `bool`, `char`, or
//! structs of those, such as `Transform`.

mod asset;
mod bindings;
mod bridge;
mod components;
mod failures;
mod messages;
pub mod reflect;
pub mod save;

pub use asset::{OxeonSource, OxeonSourceLoader};
pub use bindings::OxeonBindings;
pub use failures::{
    EnableMod, FailureAction, FailureHandler, ModFailure, ModFailureKind, ModFailurePolicy,
    ModHealth, ModStatus, RestartMod,
};

use std::collections::HashMap;

use bevy_app::{App, Plugin, Update};
use bevy_asset::prelude::*;
use bevy_ecs::prelude::*;
use bevy_ecs::reflect::AppTypeRegistry;
use bevy_reflect::{GetTypeRegistration, Reflect, TypePath};
use oxeon_diagnostics::RenderOptions;
use oxeon_runtime::{Runtime, RuntimeConfig};

use bindings::ExposedTypes;
use bridge::LoadedMod;

pub mod prelude {
    pub use crate::{
        EnableMod, FailureAction, LoadModSource, LogLevel, ModFailure, ModFailureKind,
        ModFailurePolicy, ModHealth, ModLog, ModReport, ModStatus, OxeonAppExt, OxeonMod,
        OxeonPlugin, OxeonSource, RestartMod, UnloadMod,
    };
}

/// Adds Oxeon mods to a Bevy app. Requires Bevy's `AssetPlugin`, and its
/// `TimePlugin` for mods that use `Res<Time>`.
#[derive(Default)]
pub struct OxeonPlugin {
    pub runtime: RuntimeConfig,
    /// Where to write the game's bindings (the Oxeon declarations of the
    /// types it exposes) at startup, for editors. The language server reads
    /// a file named `oxeon-bindings.ox` next to a mod or in a folder above
    /// it, so `assets/oxeon-bindings.ox` covers every mod under `assets/`
    /// (keep it out of a folder you load mods from as a whole).
    pub bindings_file: Option<std::path::PathBuf>,
    /// Reloading or removing a mod despawns the entities it spawned and
    /// removes its resources, so each version starts from scratch, with its
    /// `Startup` systems on an empty slate. For editors and playgrounds;
    /// off by default, so a game's state survives hot reloads.
    pub restart_on_reload: bool,
    /// What happens when a mod's call fails (a panic, an `Err`, running
    /// out of fuel, ...): by default ([`ModFailurePolicy::Strict`]), a
    /// panic panics the game, and any other failure disables the mod. It's
    /// the [`ModFailurePolicy`] resource, which the game can change as it
    /// runs.
    pub failure_policy: ModFailurePolicy,
}

impl Plugin for OxeonPlugin {
    fn build(&self, app: &mut App) {
        let runtime =
            Runtime::new(self.runtime.clone()).expect("failed to create the Oxeon runtime");
        app.insert_resource(OxeonRuntime(runtime))
            .insert_resource(RestartOnReload(self.restart_on_reload))
            .insert_resource(self.failure_policy.clone())
            .init_resource::<ModStatus>()
            .init_resource::<ModSpawns>()
            .init_resource::<reflect::ModTypes>()
            .init_resource::<ExposedTypes>()
            .init_resource::<OxeonBindings>()
            .init_resource::<LoadedMods>()
            .init_resource::<SourceMods>()
            .init_asset::<OxeonSource>()
            .register_asset_loader(OxeonSourceLoader)
            .register_type::<OxeonMod>()
            .add_message::<LoadModSource>()
            .add_message::<UnloadMod>()
            .add_message::<ModReport>()
            .add_message::<ModLog>()
            .add_message::<EnableMod>()
            .add_message::<RestartMod>()
            .add_systems(
                Update,
                (
                    apply_mod_sources,
                    compile_mods,
                    apply_mod_controls,
                    run_mods,
                )
                    .chain(),
            );
    }

    /// Bindings are generated once every plugin has exposed its types.
    fn finish(&self, app: &mut App) {
        let exposed = app.world().resource::<ExposedTypes>().0.clone();
        let messages = app
            .world()
            .get_resource::<bindings::ExposedMessages>()
            .map(|m| m.0.clone())
            .unwrap_or_default();
        let registry = app.world().resource::<AppTypeRegistry>().clone();
        let (mut bindings, problems) = bindings::generate(&registry.read(), &exposed, &messages);
        if let Some(source) = app.world().get_resource::<ModSource>() {
            for text in &source.0 {
                let text = format!("\n{text}\n");
                bindings.declarations.push_str(&text);
                bindings.prelude.push_str(&text);
            }
        }
        for problem in problems {
            bevy_log::warn!("{problem}");
        }
        if let Some(path) = &self.bindings_file {
            let text = format!(
                "// The types this game exposes to mods, for editors. Generated by\n\
                 // `OxeonPlugin` at startup: don't edit, it's rewritten.\n\n{}",
                bindings.declarations
            );
            // Only rewrite when it changed, so file watchers stay quiet.
            if std::fs::read_to_string(path).ok().as_deref() != Some(text.as_str())
                && let Err(e) = std::fs::write(path, text)
            {
                bevy_log::warn!("couldn't write the bindings file {}: {e}", path.display());
            }
        }
        app.insert_resource(bindings);
    }
}

/// Lets a game choose which of its types mods can use.
pub trait OxeonAppExt {
    /// Makes a component or resource available to mods, under its type
    /// name. Its fields must be numbers, `bool`, `char`, or structs of those
    /// (like `Transform`'s `Vec3`s, which are declared too), and it needs
    /// `#[derive(Reflect)]` with `#[reflect(Component)]` (or
    /// `#[reflect(Resource)]`).
    fn expose_to_mods<T: Component + Reflect + GetTypeRegistration + TypePath>(
        &mut self,
    ) -> &mut Self;

    /// Lets mods read and send a message type with `MessageReader<M>` and
    /// `MessageWriter<M>`. Add it to the app as usual too (`add_message`).
    /// Its fields must be numbers, `bool`, `char`, or structs of those, and it
    /// needs
    /// `#[derive(Reflect)]`.
    fn expose_message_to_mods<
        M: bevy_ecs::message::Message
            + Reflect
            + bevy_reflect::FromReflect
            + GetTypeRegistration
            + TypePath,
    >(
        &mut self,
    ) -> &mut Self;

    /// Gives mods Oxeon code of the game's: methods on its exposed types,
    /// constants, enums and functions. Mods are compiled with it, and
    /// editors see it with the bindings. For example:
    ///
    /// ```ignore
    /// app.expose_to_mods::<Health>().add_mod_source(
    ///     "impl Health { pub fn is_low(&self) -> bool { self.0 < 10.0 } }",
    /// );
    /// ```
    fn add_mod_source(&mut self, source: &str) -> &mut Self;

    /// Updates values of a mod's type (by its path in the mod, like
    /// `Health`) whose fields changed in ways matching fields by name
    /// can't follow: run on saved data when it's loaded, and on what
    /// entities hold when a reload changes the type. A rename is simpler
    /// with `#[oxeon(was = "old")]` on the field.
    ///
    /// ```ignore
    /// app.add_mod_migration("Health", |v| {
    ///     // `hp` was out of 10; now it's out of 100.
    ///     if let SavedValue::Struct(f) = v
    ///         && let Some(SavedValue::Float(hp)) = f.get_mut("hp")
    ///     {
    ///         *hp *= 10.0;
    ///     }
    /// });
    /// ```
    fn add_mod_migration(
        &mut self,
        path: &str,
        migration: impl Fn(&mut save::SavedValue) + Send + Sync + 'static,
    ) -> &mut Self;
}

/// Oxeon code the game added with [`OxeonAppExt::add_mod_source`].
#[derive(Resource, Default)]
struct ModSource(Vec<String>);

impl OxeonAppExt for App {
    fn add_mod_migration(
        &mut self,
        path: &str,
        migration: impl Fn(&mut save::SavedValue) + Send + Sync + 'static,
    ) -> &mut Self {
        self.world_mut()
            .get_resource_or_init::<save::ModMigrations>()
            .0
            .entry(path.to_owned())
            .or_default()
            .push(Box::new(migration));
        self
    }

    fn add_mod_source(&mut self, source: &str) -> &mut Self {
        self.world_mut()
            .get_resource_or_init::<ModSource>()
            .0
            .push(source.to_owned());
        self
    }

    fn expose_to_mods<T: Component + Reflect + GetTypeRegistration + TypePath>(
        &mut self,
    ) -> &mut Self {
        self.register_type::<T>();
        self.world_mut()
            .get_resource_or_init::<ExposedTypes>()
            .0
            .push(std::any::TypeId::of::<T>());
        self
    }

    fn expose_message_to_mods<
        M: bevy_ecs::message::Message
            + Reflect
            + bevy_reflect::FromReflect
            + GetTypeRegistration
            + TypePath,
    >(
        &mut self,
    ) -> &mut Self {
        self.register_type::<M>();
        let id = std::any::TypeId::of::<M>();
        let world = self.world_mut();
        world
            .get_resource_or_init::<bindings::ExposedMessages>()
            .0
            .push(id);
        world
            .get_resource_or_init::<messages::MessageFnsMap>()
            .0
            .insert(id, messages::MessageFns::of::<M>());
        self
    }
}

/// The shared Wasmtime engine used for every mod.
#[derive(Resource, Clone)]
pub struct OxeonRuntime(pub Runtime);

/// Marks an entity as an Oxeon mod, backed by a `.ox` source asset. Keeping
/// the handle keeps the mod loaded.
#[derive(Component, Reflect, Clone)]
pub struct OxeonMod(pub Handle<OxeonSource>);

/// Mods that compiled, by source asset.
#[derive(Resource, Default)]
struct LoadedMods(HashMap<AssetId<OxeonSource>, LoadedMod>);

/// Adds a mod from its source text, not a file: for editors and
/// playgrounds that hold the source themselves. A mod with the same name
/// is replaced, which recompiles it the way a hot reload does: if the new
/// source doesn't compile, the previous version keeps running.
#[derive(bevy_ecs::message::Message, Clone, Debug)]
pub struct LoadModSource {
    pub name: String,
    pub source: String,
}

/// Removes a mod added with [`LoadModSource`].
#[derive(bevy_ecs::message::Message, Clone, Debug)]
pub struct UnloadMod {
    pub name: String,
}

/// What happened to a mod, for showing it to whoever wrote it. A mod is
/// named by its asset path, or by the name it was loaded with.
#[derive(bevy_ecs::message::Message, Clone, Debug, PartialEq)]
pub enum ModReport {
    /// It compiled and runs (again, after a reload).
    /// `notes` are the compiler's notes: functions it couldn't compile yet,
    /// and why (the rest of the mod runs without them), and warnings about
    /// systems that `plugin` adds but that won't run.
    Loaded {
        name: String,
        systems: Vec<String>,
        notes: Vec<String>,
    },
    /// It doesn't compile. `kept_previous` says whether an earlier version
    /// keeps running.
    CompileFailed {
        name: String,
        errors: Vec<String>,
        kept_previous: bool,
    },
    /// A call of one of its systems (or its `plugin`) failed: why, and
    /// what the game's [`ModFailurePolicy`] did about it.
    Failed(ModFailure),
}

/// A message a mod logged with `info!`, `println!` and the like. It's also
/// written to Bevy's log (`println!` at the info level, `eprintln!` at the
/// error level), prefixed with the mod's name.
#[derive(bevy_ecs::message::Message, Clone, Debug, PartialEq)]
pub struct ModLog {
    pub name: String,
    pub level: LogLevel,
    pub text: String,
}

pub use oxeon_compiler::format::Level as LogLevel;

/// [`OxeonPlugin::restart_on_reload`].
#[derive(Resource)]
struct RestartOnReload(bool);

/// The entities each mod spawned (that may still exist), by mod path.
#[derive(Resource, Default)]
pub(crate) struct ModSpawns(pub HashMap<String, Vec<Entity>>);

impl ModSpawns {
    /// Records an entity a mod spawned.
    pub(crate) fn add(&mut self, world_has: impl Fn(Entity) -> bool, path: &str, e: Entity) {
        let list = self.0.entry(path.to_owned()).or_default();
        // Mods that spawn and despawn all the time (bullets) would grow the
        // list forever: drop the ones that are gone now and then.
        if list.len() >= 256 && list.len().is_power_of_two() {
            list.retain(|e| world_has(*e));
        }
        list.push(e);
    }
}

/// Despawns what a mod spawned and removes its resources.
fn restart_mod(world: &mut World, path: &str) {
    let spawned = world
        .resource_mut::<ModSpawns>()
        .0
        .remove(path)
        .unwrap_or_default();
    for e in spawned {
        if world.get_entity(e).is_ok() {
            world.despawn(e);
        }
    }
    components::remove_mod_resources(world, path);
}

/// Mods added from source text, by name.
#[derive(Resource, Default)]
struct SourceMods(HashMap<String, (Handle<OxeonSource>, Entity)>);

/// Applies [`LoadModSource`] and [`UnloadMod`].
fn apply_mod_sources(
    mut commands: Commands,
    mut loads: MessageReader<LoadModSource>,
    mut unloads: MessageReader<UnloadMod>,
    mut sources: ResMut<Assets<OxeonSource>>,
    mut mods: ResMut<SourceMods>,
) {
    for LoadModSource { name, source } in loads.read() {
        if let Some((handle, _)) = mods.0.get(name)
            && let Some(mut existing) = sources.get_mut(handle)
        {
            existing.source = source.clone();
            continue;
        }
        let handle = sources.add(OxeonSource {
            source: source.clone(),
            name: Some(name.clone()),
        });
        let entity = commands.spawn(OxeonMod(handle.clone())).id();
        mods.0.insert(name.clone(), (handle, entity));
    }
    for UnloadMod { name } in unloads.read() {
        // Dropping the last handles unloads the mod.
        if let Some((_, entity)) = mods.0.remove(name) {
            commands.entity(entity).despawn();
        }
    }
}

/// Compiles mods when they load or change. Recompiling replaces the
/// running module; game state lives in the ECS, so nothing is lost. A
/// version that doesn't compile leaves the previous one running.
// A Bevy system: its parameters are what it uses.
#[allow(clippy::too_many_arguments)]
fn compile_mods(
    mut events: MessageReader<AssetEvent<OxeonSource>>,
    sources: Res<Assets<OxeonSource>>,
    server: Res<AssetServer>,
    bindings: Res<OxeonBindings>,
    runtime: Res<OxeonRuntime>,
    mut mods: ResMut<LoadedMods>,
    mut reports: MessageWriter<ModReport>,
    mut commands: Commands,
    restart: Res<RestartOnReload>,
) {
    let restart = restart.0;
    // A change can arrive as several events; handle each mod once.
    let mut changed = Vec::new();
    for event in events.read() {
        match event {
            // Sent on the first load and after every reload (as is `Modified`).
            AssetEvent::LoadedWithDependencies { id } => {
                if !changed.contains(id) {
                    changed.push(*id);
                }
            }
            // A source given as text only gets these. (A file gets them too,
            // a frame before `LoadedWithDependencies`: compiling it twice
            // would run its `Startup` systems twice.)
            AssetEvent::Added { id } | AssetEvent::Modified { id } => {
                if sources.get(*id).is_some_and(|s| s.name.is_some()) && !changed.contains(id) {
                    changed.push(*id);
                }
            }
            AssetEvent::Removed { id } | AssetEvent::Unused { id } => {
                if let Some(m) = mods.0.remove(id) {
                    commands.queue(move |world: &mut World| {
                        reflect::unregister(world, &m.path);
                        if restart {
                            restart_mod(world, &m.path);
                        } else {
                            components::remove_mod_resources(world, &m.path);
                        }
                    });
                }
                changed.retain(|c| c != id);
            }
        }
    }
    for id in changed {
        let Some(source) = sources.get(id) else {
            continue;
        };
        let path = match &source.name {
            Some(name) => name.clone(),
            None => server
                .get_path(id)
                .map_or_else(|| "mod".to_owned(), |p| p.to_string()),
        };
        let options = oxeon_compiler::Options {
            file: Some(path.clone()),
            ..Default::default()
        };
        let compiled =
            match oxeon_compiler::compile_with_options(&source.source, &bindings.prelude, &options)
            {
                Ok(compiled) => compiled,
                Err(errors) => {
                    for e in &errors {
                        bevy_log::error!(
                            "{}",
                            e.render(&path, &source.source, RenderOptions::default())
                        );
                    }
                    let kept_previous = mods.0.contains_key(&id);
                    if kept_previous {
                        bevy_log::warn!(
                            "{path}: keeping the previous version until the errors are fixed"
                        );
                    }
                    reports.write(ModReport::CompileFailed {
                        name: path.clone(),
                        errors: errors
                            .iter()
                            .map(|e| e.render_plain(&path, &source.source))
                            .collect(),
                        kept_previous,
                    });
                    continue;
                }
            };
        // Warnings, and notes about what isn't compiled (and so won't run):
        // both at the warning level, so a mod never does less silently.
        for w in &compiled.warnings {
            bevy_log::warn!(
                "{}",
                w.render(&path, &source.source, RenderOptions::default())
            );
        }
        for s in &compiled.systems {
            if let Some(schedule) = &s.schedule
                && !matches!(schedule.as_str(), "Startup" | "Update")
            {
                bevy_log::warn!(
                    "{path}: `{}` uses the schedule `{schedule}`, which mods can't use yet",
                    s.name
                );
            }
        }
        let instance = runtime
            .0
            .load(&compiled.wasm)
            .and_then(|module| runtime.0.instantiate(&module));
        match instance {
            Ok(instance) => {
                bevy_log::info!("loaded {path} ({} system(s))", compiled.systems.len());
                reports.write(ModReport::Loaded {
                    name: path.clone(),
                    systems: compiled.systems.iter().map(|s| s.name.clone()).collect(),
                    notes: compiled
                        .warnings
                        .iter()
                        .filter(|w| {
                            w.severity == oxeon_diagnostics::Severity::Note
                                || w.code == Some("system_wont_run")
                        })
                        .map(|w| w.render_plain(&path, &source.source))
                        .collect(),
                });
                let layouts = compiled
                    .layouts
                    .iter()
                    .map(|l| (l.name.clone(), l.clone()))
                    .collect();
                {
                    let (path, types, layouts) = (
                        path.clone(),
                        compiled.types.clone(),
                        compiled.layouts.clone(),
                    );
                    commands.queue(move |world: &mut World| {
                        reflect::register(world, &path, &types, &layouts);
                    });
                }
                if restart && let Some(old) = mods.0.get(&id) {
                    let path = old.path.clone();
                    commands.queue(move |world: &mut World| restart_mod(world, &path));
                }
                mods.0.insert(
                    id,
                    LoadedMod {
                        path,
                        instance,
                        systems: compiled.systems,
                        layouts,
                        command_components: compiled.command_components,
                        log_sites: compiled.log_sites,
                        has_plugin: compiled
                            .functions
                            .iter()
                            .any(|f| f.name == "plugin" && f.params.len() == 1),
                        last_run: HashMap::new(),
                        cursors: HashMap::new(),
                        messages_seen: HashMap::new(),
                        started: false,
                        disabled: false,
                        failures: Default::default(),
                    },
                );
            }
            Err(e) => {
                bevy_log::error!("{path}: {e}");
                reports.write(ModReport::CompileFailed {
                    name: path.clone(),
                    errors: vec![e.to_string()],
                    kept_previous: mods.0.contains_key(&id),
                });
            }
        }
    }
}

/// Applies [`EnableMod`] and [`RestartMod`].
fn apply_mod_controls(
    mut enables: MessageReader<EnableMod>,
    mut restarts: MessageReader<RestartMod>,
    mut mods: ResMut<LoadedMods>,
    mut commands: Commands,
    restart: Res<RestartOnReload>,
) {
    fn find<'m>(mods: &'m mut LoadedMods, name: &str) -> Option<&'m mut bridge::LoadedMod> {
        let found = mods.0.values_mut().find(|m| m.path == name);
        if found.is_none() {
            bevy_log::warn!("there's no mod named {name} to enable or restart");
        }
        found
    }
    for EnableMod { name, system } in enables.read() {
        let Some(m) = find(&mut mods, name) else {
            continue;
        };
        match system {
            Some(system) => {
                m.failures.disabled.remove(system);
                m.failures.counts.remove(system);
            }
            None => {
                m.disabled = false;
                m.failures = Default::default();
            }
        }
    }
    for RestartMod { name } in restarts.read() {
        let Some(m) = find(&mut mods, name) else {
            continue;
        };
        m.disabled = false;
        m.failures = Default::default();
        m.started = false;
        if restart.0 {
            let path = m.path.clone();
            commands.queue(move |world: &mut World| restart_mod(world, &path));
        }
    }
}

/// Runs each loaded mod's systems for this frame. A failed call changes
/// nothing; the [`ModFailurePolicy`] says whether the system, or the mod,
/// keeps running. The game keeps running either way.
fn run_mods(world: &mut World) {
    world
        .get_resource_or_init::<messages::ModMessages>()
        .new_frame();
    let policy = world.get_resource_or_init::<ModFailurePolicy>().clone();
    world.resource_scope(|world, mut mods: Mut<LoadedMods>| {
        let bindings = world.resource::<OxeonBindings>().clone();
        for m in mods.0.values_mut() {
            if m.disabled {
                continue;
            }
            let first_run = !m.started;
            if first_run && m.has_plugin {
                match bridge::run_plugin(world, m) {
                    Ok(()) => m.failures.succeeded("plugin"),
                    Err(e) => {
                        // Nothing runs without its `plugin`: it runs again
                        // next frame, or the mod stops.
                        if failed(world, &policy, m, "plugin", e) != FailureAction::Skip {
                            m.disabled = true;
                        }
                        continue;
                    }
                }
            }
            m.started = true;
            for system in m.systems.clone() {
                let runs = match system.schedule.as_deref() {
                    Some("Update") => true,
                    Some("Startup") => first_run,
                    _ => false,
                };
                if !runs || m.failures.disabled.contains(&system.name) {
                    continue;
                }
                match bridge::run_system(world, &bindings, m, &system) {
                    Ok(()) => m.failures.succeeded(&system.name),
                    Err(e) => {
                        match failed(world, &policy, m, &system.name, e) {
                            FailureAction::Skip => {}
                            FailureAction::DisableSystem => {
                                m.failures.disabled.insert(system.name.clone());
                            }
                            // (`failed` panicked for `Panic`.)
                            FailureAction::DisableMod | FailureAction::Panic => m.disabled = true,
                        }
                        // The mod's later systems may count on what this
                        // one didn't do: none runs until next frame.
                        break;
                    }
                }
            }
        }
        let status = mods
            .0
            .values()
            .map(|m| {
                let mut disabled_systems: Vec<String> =
                    m.failures.disabled.iter().cloned().collect();
                disabled_systems.sort();
                let health = ModHealth {
                    running: !m.disabled,
                    disabled_systems,
                    failures: m.failures.counts.values().map(|c| c.1).sum(),
                    last_failure: m.failures.last.clone(),
                };
                (m.path.clone(), health)
            })
            .collect();
        world.resource_mut::<ModStatus>().set(status);
    });
}

/// Counts a failed call, asks the policy what to do, and reports both.
fn failed(
    world: &mut World,
    policy: &ModFailurePolicy,
    m: &mut bridge::LoadedMod,
    system: &str,
    e: failures::CallFailure,
) -> FailureAction {
    let (in_a_row, total) = m.failures.failed(system);
    let mut failure = ModFailure {
        name: m.path.clone(),
        system: system.to_owned(),
        kind: e.kind,
        error: e.message,
        in_a_row,
        total,
        action: FailureAction::Skip,
    };
    failure.action = policy.decide(&failure);
    // Every failure is logged; one that repeats is summed up once a
    // second, so the log shows it without filling up.
    let now = world
        .get_resource::<bevy_time::Time<bevy_time::Real>>()
        .map(|t| t.elapsed());
    let (last, held) = m
        .failures
        .logged
        .entry(system.to_owned())
        .or_insert((None, 0));
    let due = match (now, *last) {
        (Some(now), Some(last)) => now.saturating_sub(last) >= std::time::Duration::from_secs(1),
        _ => true,
    };
    let stops = failure.action != FailureAction::Skip;
    if due || stops {
        let (path, error) = (&m.path, &failure.error);
        let also = match *held {
            0 => String::new(),
            n => format!(
                " (and {n} more time{} since the last report)",
                if n == 1 { "" } else { "s" }
            ),
        };
        let what = match failure.action {
            FailureAction::Skip => "it runs again next frame".to_owned(),
            FailureAction::DisableSystem => "so it's disabled".to_owned(),
            FailureAction::DisableMod => "so the mod is disabled".to_owned(),
            FailureAction::Panic => "so the game panics".to_owned(),
        };
        let times = if in_a_row > 1 {
            format!(" {in_a_row} times in a row")
        } else {
            String::new()
        };
        bevy_log::error!("{path}: `{system}` failed{times}{also}, {what}: {error}");
        *last = now;
        *held = 0;
    } else {
        *held += 1;
    }
    m.failures.last = Some(failure.clone());
    let action = failure.action;
    if action == FailureAction::Panic {
        // As a panic in the game's own system would.
        panic!(
            "mod {}: `{}` failed: {}",
            failure.name, failure.system, failure.error
        );
    }
    world.write_message(ModReport::Failed(failure));
    action
}
