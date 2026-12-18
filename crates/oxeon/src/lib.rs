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
//! `Entity` and `With`, `Without`, `Changed` and `Added` filters. They're
//! Bevy systems, in `Update` (or `PreUpdate`, `PostUpdate`, `FixedUpdate`,
//! ...), run in parallel with the game's systems as Bevy runs any system,
//! and in the [`ModSystems`] set; `Startup` systems run when the mod loads.
//! Fields must be numbers, `bool`, `char`, or structs of those, such as
//! `Transform`.

mod asset;
mod bindings;
mod bridge;
mod captures;
mod components;
pub mod editor;
mod events;
mod failures;
mod handles;
mod heap;
mod messages;
mod methods;
mod reach;
pub mod reflect;
pub mod save;
mod systems;
mod values;

pub use asset::{OxeonSource, OxeonSourceLoader};
pub use bindings::OxeonBindings;
pub use failures::{
    FailureAction, FailureHandler, ModFailure, ModFailureKind, ModFailurePolicy, ModHealth,
    ModPanic, ModStatus,
};
pub use methods::IntoModMethod;
/// Diagnostics, as [`ModReport::CompileFailed`] carries them.
pub use oxeon_diagnostics as diagnostics;
pub use reach::{HiddenFromMods, OwnedByMod};
pub use systems::{ModSystems, resume_observers};

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use bevy_app::{App, First, Plugin};
use bevy_asset::prelude::*;
use bevy_ecs::prelude::*;
use bevy_ecs::reflect::AppTypeRegistry;
use bevy_reflect::{GetTypeRegistration, Reflect, TypePath};
use oxeon_diagnostics::RenderOptions;
use oxeon_runtime::{Runtime, RuntimeConfig};

use bindings::ExposedTypes;
use bridge::LoadedMod;

pub mod prelude {
    #[cfg(all(feature = "os", not(target_arch = "wasm32")))]
    pub use crate::LoadGameModule;
    pub use crate::{
        FailureAction, LoadModSource, LogLevel, ModFailure, ModFailureKind, ModFailurePolicy,
        ModHealth, ModLog, ModPanic, ModReport, ModStatus, ModSystems, OxeonAppExt, OxeonMod,
        OxeonPlugin, OxeonSource, UnloadMod,
    };
}

/// Adds Oxeon mods to a Bevy app. Requires Bevy's `AssetPlugin`, and its
/// `TimePlugin` for mods that use `Res<Time>`.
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
    /// The fuel all of a mod's calls in one frame may use together, on top
    /// of each call's own budget
    /// ([`RuntimeConfig::fuel_per_instance`](oxeon_runtime::RuntimeConfig)),
    /// so a mod with many systems can't take more of a frame than one with
    /// few. A call that finds it used up runs out of fuel, as one that
    /// spends its own budget does. By default ten calls' worth (100
    /// million); `None` for no limit.
    pub fuel_per_frame: Option<u64>,
    /// The most instances a mod may have, so that many of its systems can
    /// run at the same time; one more waits for one to be free. Each has
    /// its own memory, so a mod may use up to this many times
    /// [`RuntimeConfig::max_memory_bytes`](oxeon_runtime::RuntimeConfig).
    /// 4 by default.
    pub instances_per_mod: usize,
    /// Integer arithmetic in mods panics when it overflows (`attempt to add
    /// with overflow`), as in Rust's debug builds; `false` makes it wrap, as
    /// release builds do. On by default. Applies to mods compiled from now
    /// on, not to those compiled ahead of time.
    pub overflow_checks: bool,
    /// The shared names (`common@0.1#9f3c..`, which `oxeon build` prints
    /// for a mod package) whose resources and components mods compiled
    /// ahead of time (`.wasm` files) may share with the other mods
    /// depending on that package. The game's to give: a module could list
    /// any name, to reach the values of the mods sharing it, so the names
    /// it lists aren't taken from it. Empty by default: a module compiled
    /// ahead of time using a dependency's shared types is refused. A game's
    /// own module (`LoadGameModule::sharing`), or a module the game adds
    /// itself ([`OxeonSource::shared`]), has its own list instead.
    pub precompiled_shared: Vec<String>,
}

impl Default for OxeonPlugin {
    fn default() -> Self {
        OxeonPlugin {
            runtime: RuntimeConfig::default(),
            bindings_file: None,
            restart_on_reload: false,
            failure_policy: ModFailurePolicy::default(),
            fuel_per_frame: Some(100_000_000),
            instances_per_mod: 4,
            overflow_checks: true,
            precompiled_shared: Vec::new(),
        }
    }
}

/// [`OxeonPlugin::instances_per_mod`].
#[derive(Resource)]
struct InstancesPerMod(usize);

/// [`OxeonPlugin::fuel_per_frame`].
#[derive(Resource)]
struct FuelPerFrame(Option<u64>);

/// [`OxeonPlugin::overflow_checks`].
#[derive(Resource)]
#[cfg_attr(not(feature = "compiler"), allow(dead_code))]
struct OverflowChecks(bool);

impl Plugin for OxeonPlugin {
    fn build(&self, app: &mut App) {
        let runtime =
            Runtime::new(self.runtime.clone()).expect("failed to create the Oxeon runtime");
        failures::install_panic_hook();
        app.insert_resource(OxeonRuntime(runtime))
            .insert_resource(RestartOnReload(self.restart_on_reload))
            .insert_resource(FuelPerFrame(self.fuel_per_frame))
            .insert_resource(InstancesPerMod(self.instances_per_mod))
            .insert_resource(OverflowChecks(self.overflow_checks))
            .insert_resource(self.failure_policy.clone())
            .init_resource::<ModStatus>()
            .init_resource::<ModSpawns>()
            .init_resource::<reflect::ModTypes>()
            .init_resource::<ExposedTypes>()
            .init_resource::<OxeonBindings>()
            .init_resource::<LoadedMods>()
            .init_resource::<PendingMods>()
            .init_resource::<systems::ModFrame>()
            .init_resource::<messages::ModMessages>()
            .init_resource::<events::ModTriggers>()
            .init_resource::<SourceMods>()
            .init_asset::<OxeonSource>()
            .register_asset_loader(OxeonSourceLoader {
                precompiled_shared: self.precompiled_shared.clone(),
            })
            .register_type::<OxeonMod>()
            .add_message::<LoadModSource>()
            .add_message::<UnloadMod>()
            .add_message::<ModReport>()
            .add_message::<ModLog>()
            // Loading changes the other schedules, so it's done in `First`,
            // while they aren't running.
            .add_systems(
                First,
                (
                    new_frame,
                    drop_captures,
                    apply_mod_sources,
                    compile_mods,
                    install_mods,
                    resume_observers,
                )
                    .chain(),
            );
        // Mods' queries skip what the host hides: known before any mod's
        // system is built.
        app.world_mut().register_component::<HiddenFromMods>();
        // (`GameGrants` is only there in a game run on `oxeon-game`: a world
        // with one more resource iterates its queries in another order.)
        #[cfg(all(feature = "os", not(target_arch = "wasm32")))]
        app.init_resource::<GameGrants>()
            .add_message::<LoadGameModule>()
            .add_systems(
                First,
                apply_game_modules
                    .after(apply_mod_sources)
                    .before(compile_mods),
            );
    }

    /// Bindings are generated once every plugin has exposed its types.
    fn finish(&self, app: &mut App) {
        let mut exposed = app.world().resource::<ExposedTypes>().0.clone();
        let messages = app
            .world()
            .get_resource::<bindings::ExposedMessages>()
            .map(|m| m.0.clone())
            .unwrap_or_default();
        let events = app
            .world()
            .get_resource::<bindings::ExposedEvents>()
            .map(|m| m.0.clone())
            .unwrap_or_default();
        let registry = app.world().resource::<AppTypeRegistry>().clone();
        let methods = app
            .world()
            .get_resource::<methods::ExposedMethods>()
            .map(|m| m.0.clone())
            .unwrap_or_default();
        if let Some(bevy) = app.world().get_resource::<bindings::ExposeBevy>() {
            exposed = bindings::with_bevy_components(&registry.read(), exposed, bevy.world);
        }
        let (mut bindings, problems) =
            bindings::generate(&registry.read(), &exposed, &messages, &events, &methods);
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

    /// Lets mods observe an event type: a mod's `plugin` adds a function
    /// taking `On<E>` first with `app.add_observer(..)`, and the host calls
    /// it each time the game triggers an `E` (`commands.trigger(..)`),
    /// when Bevy runs observers, as it would a Rust observer. Mods trigger
    /// it too (`commands.trigger(..)`), for the game's observers and
    /// theirs. Its fields cross as a message's do, and it needs
    /// `#[derive(Reflect)]`.
    fn expose_event_to_mods<
        E: for<'a> Event<Trigger<'a>: Default>
            + Reflect
            + bevy_reflect::FromReflect
            + GetTypeRegistration
            + TypePath,
    >(
        &mut self,
    ) -> &mut Self;

    /// [`OxeonAppExt::expose_event_to_mods`], for an event only the host
    /// triggers: mods observe it, and a mod's `commands.trigger(..)` of it
    /// fails the mod's call (so no mod can make another hear one the host
    /// didn't send, as the editor's events for its plugins).
    fn expose_host_event_to_mods<
        E: for<'a> Event<Trigger<'a>: Default>
            + Reflect
            + bevy_reflect::FromReflect
            + GetTypeRegistration
            + TypePath,
    >(
        &mut self,
    ) -> &mut Self;

    /// Gives mods a method of the resource `R`: a Rust function of the
    /// game's, which a mod's system that takes `Res<R>` calls as Rust code
    /// does. `params` names its arguments (for the declarations mods and
    /// editors see). For example:
    ///
    /// ```ignore
    /// app.expose_method_to_mods("pressed", &["input"], |keys: &ButtonInput<KeyCode>, input: KeyCode| {
    ///     keys.pressed(input)
    /// });
    /// // In a mod: `fn steer(keys: Res<ButtonInput<KeyCode>>) { if keys.pressed(KeyCode::ArrowLeft) { .. } }`
    /// ```
    ///
    /// It takes up to four arguments, each a type that crosses as a field
    /// does (numbers, `bool`, `char`, `String`, structs and enums of those,
    /// `Option`s and `Vec`s), and returns `()`, a number, `bool` or `char`.
    /// It runs on a copy of `R` made when the system's call starts (kept
    /// while `R` doesn't change), so `R` must be `Clone`, and reflected
    /// (`#[derive(Reflect)]`) for its name.
    ///
    /// Its arguments are the mod's to choose: a panic in it (an index the
    /// mod passed, past the end) fails the mod's call, reported as the
    /// [`ModFailurePolicy`] says, and the copy of `R` it ran on is dropped.
    /// With `panic = "abort"` a panic still ends the game, so a method
    /// should check what it's given.
    fn expose_method_to_mods<R, M>(
        &mut self,
        name: &str,
        params: &[&str],
        method: impl IntoModMethod<R, M>,
    ) -> &mut Self
    where
        R: Resource + Clone + bevy_reflect::Typed + TypePath;

    /// Gives mods Bevy's built-ins a 2D game uses, with Bevy's names and
    /// constructors: the components `Transform`, `Sprite`, `Camera2d`,
    /// `Text2d`, `TextColor`, Bevy UI's `Node`, `Text`, `BackgroundColor`
    /// and `BorderColor` (those the game has: Bevy's plugins register
    /// them), `ChildOf` (a UI node's parent), the types their fields use (`Color` and its color
    /// spaces, `Handle<Image>`, ...), and `ButtonInput`'s `pressed`,
    /// `just_pressed` and `just_released` for `KeyCode` and `MouseButton`.
    /// A mod then writes what a Bevy system does:
    ///
    /// ```ignore
    /// fn setup(mut commands: Commands) {
    ///     commands.spawn(Camera2d);
    ///     commands.spawn((Sprite::from_color(Color::srgb(0.2, 0.6, 1.0), Vec2::new(40.0, 40.0)), Transform::from_xyz(0.0, -200.0, 0.0)));
    /// }
    /// fn steer(keys: Res<ButtonInput<KeyCode>>, mut players: Query<&mut Transform, With<Sprite>>) {
    ///     if keys.pressed(KeyCode::ArrowLeft) { .. }
    /// }
    /// ```
    fn expose_bevy_to_mods(&mut self) -> &mut Self;

    /// Gives mods Bevy UI alone, of what [`Self::expose_bevy_to_mods`]
    /// gives: `Node`, `Text`, `TextColor`, `TextFont`, `BackgroundColor`,
    /// `BorderColor`, `ImageNode`, `ChildOf`, `Children`, `Button` and its
    /// press `Activate`, and the types their fields use. Not `Transform`,
    /// `Sprite`, `Camera2d` or `Text2d`, and no input: mods get no
    /// `ButtonInput` (nor any keyboard or mouse message, as none is exposed
    /// unless the app does it). For a host whose mods draw only in the
    /// nodes it gives them, and mustn't read what its user types, as the
    /// editor's plugins. (After `expose_bevy_to_mods`, it changes nothing.)
    fn expose_bevy_ui_to_mods(&mut self) -> &mut Self;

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

    fn expose_method_to_mods<R, M>(
        &mut self,
        name: &str,
        params: &[&str],
        method: impl IntoModMethod<R, M>,
    ) -> &mut Self
    where
        R: Resource + Clone + bevy_reflect::Typed + TypePath,
    {
        let method = methods::method::<R, M, _>(name, params, method);
        self.world_mut()
            .get_resource_or_init::<methods::ExposedMethods>()
            .0
            .push(Arc::new(method));
        self
    }

    fn expose_bevy_ui_to_mods(&mut self) -> &mut Self {
        // The components are found by type path when bindings are made,
        // once every plugin has registered its types.
        if !self.world().contains_resource::<bindings::ExposeBevy>() {
            self.world_mut()
                .insert_resource(bindings::ExposeBevy { world: false });
        }
        // (`ChildOf` puts UI nodes in panels; Bevy's UI plugin registers
        // the rest.)
        // Bevy UI's button, and its press (what Bevy's `ButtonPlugin`
        // triggers when the button is clicked), for mods' observers.
        #[cfg(feature = "ui")]
        self.register_type::<bevy_ui_widgets::Button>()
            .expose_event_to_mods::<bevy_ui_widgets::Activate>();
        self.register_type::<bevy_ecs::hierarchy::ChildOf>()
            .register_type::<bevy_ecs::hierarchy::Children>()
    }

    fn expose_bevy_to_mods(&mut self) -> &mut Self {
        use bevy_input::ButtonInput;
        use bevy_input::keyboard::KeyCode;
        use bevy_input::mouse::MouseButton;
        self.world_mut()
            .insert_resource(bindings::ExposeBevy { world: true });
        self.expose_bevy_ui_to_mods()
            .register_type::<KeyCode>()
            .register_type::<MouseButton>()
            .expose_method_to_mods(
                "pressed",
                &["input"],
                |keys: &ButtonInput<KeyCode>, input: KeyCode| keys.pressed(input),
            )
            .expose_method_to_mods(
                "just_pressed",
                &["input"],
                |keys: &ButtonInput<KeyCode>, input: KeyCode| keys.just_pressed(input),
            )
            .expose_method_to_mods(
                "just_released",
                &["input"],
                |keys: &ButtonInput<KeyCode>, input: KeyCode| keys.just_released(input),
            )
            .expose_method_to_mods(
                "pressed",
                &["input"],
                |buttons: &ButtonInput<MouseButton>, input: MouseButton| buttons.pressed(input),
            )
            .expose_method_to_mods(
                "just_pressed",
                &["input"],
                |buttons: &ButtonInput<MouseButton>, input: MouseButton| {
                    buttons.just_pressed(input)
                },
            )
            .expose_method_to_mods(
                "just_released",
                &["input"],
                |buttons: &ButtonInput<MouseButton>, input: MouseButton| {
                    buttons.just_released(input)
                },
            )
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

    fn expose_event_to_mods<
        E: for<'a> Event<Trigger<'a>: Default>
            + Reflect
            + bevy_reflect::FromReflect
            + GetTypeRegistration
            + TypePath,
    >(
        &mut self,
    ) -> &mut Self {
        self.register_type::<E>();
        let id = std::any::TypeId::of::<E>();
        let world = self.world_mut();
        world
            .get_resource_or_init::<bindings::ExposedEvents>()
            .0
            .push(id);
        world
            .get_resource_or_init::<events::EventFnsMap>()
            .0
            .insert(id, events::EventFns::of::<E>());
        self
    }

    fn expose_host_event_to_mods<
        E: for<'a> Event<Trigger<'a>: Default>
            + Reflect
            + bevy_reflect::FromReflect
            + GetTypeRegistration
            + TypePath,
    >(
        &mut self,
    ) -> &mut Self {
        self.expose_event_to_mods::<E>();
        let id = std::any::TypeId::of::<E>();
        if let Some(fns) = self
            .world_mut()
            .resource_mut::<events::EventFnsMap>()
            .0
            .get_mut(&id)
        {
            fns.mods_trigger = false;
        }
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
struct LoadedMods(HashMap<AssetId<OxeonSource>, Installed>);

/// A loaded mod, and the schedules its systems are in.
struct Installed {
    m: Arc<LoadedMod>,
    /// Its observers' entities.
    observers: Vec<Entity>,
    schedules: Vec<bevy_ecs::intern::Interned<dyn bevy_ecs::schedule::ScheduleLabel>>,
}

/// What [`install_mods`] does next, from [`compile_mods`].
#[derive(Resource, Default)]
struct PendingMods(Vec<Pending>);

enum Pending {
    /// A mod compiled: load it, replacing a previous version.
    Install {
        id: AssetId<OxeonSource>,
        path: String,
        compiled: Box<oxeon_compiler::Compiled>,
        layouts: oxeon_compiler::layout::Layouts,
        module: oxeon_runtime::LoadedModule,
        /// The game's methods it calls, checked.
        methods: Vec<methods::Resolved>,
        /// Its grants, for the game's own module.
        os: Option<Arc<oxeon_runtime::OsGrants>>,
        /// Its dependencies' shared types, held for it (given back if it's
        /// dropped uninstalled).
        shared: components::Reservation,
    },
    /// A mod was removed.
    Remove(AssetId<OxeonSource>),
}

/// Adds a mod from its source text, not a file: for editors and
/// playgrounds that hold the source themselves. A mod with the same name
/// is replaced, which recompiles it the way a hot reload does: if the new
/// source doesn't compile, the previous version keeps running.
#[derive(bevy_ecs::message::Message, Clone, Debug)]
pub struct LoadModSource {
    pub name: String,
    pub source: String,
}

/// Loads a game's own module: the root module of a package with `[game]`,
/// which `oxeon` compiled (with its metadata, for these bindings). It runs
/// as a mod does, its systems on the game's schedules, and reaches the
/// operating system as `os` allows, as a program does; mods never do. A
/// module with the same name is replaced, as a hot reload replaces a mod.
/// For `oxeon-game`, the runner games written in Oxeon run on.
///
/// Its native code, compiled ahead of time by `oxeon`
/// ([`LoadGameModule::with_code`]), loads without a compiler; without it,
/// the module is compiled here, which needs the `compiler` feature.
#[cfg(all(feature = "os", not(target_arch = "wasm32")))]
#[derive(bevy_ecs::message::Message, Clone, Debug)]
pub struct LoadGameModule {
    pub name: String,
    pub module: Vec<u8>,
    pub os: oxeon_runtime::OsGrants,
    code: Option<Arc<[u8]>>,
    shared: Vec<String>,
}

#[cfg(all(feature = "os", not(target_arch = "wasm32")))]
impl LoadGameModule {
    /// The game's module `module` (with its metadata), named `name`,
    /// reaching the operating system as `os` allows.
    pub fn new(name: String, module: Vec<u8>, os: oxeon_runtime::OsGrants) -> Self {
        LoadGameModule {
            name,
            module,
            os,
            code: None,
            shared: Vec::new(),
        }
    }

    /// With `names`, the shared names (`common@0.1#9f3c..`) of the
    /// dependencies whose resources and components the module shares with
    /// mods depending on them: whoever compiled it says, as `oxeon` does
    /// for a game it runs or builds (the module's own list isn't taken).
    /// Without them, a module using a dependency's shared types is refused.
    pub fn sharing(self, names: Vec<String>) -> Self {
        LoadGameModule {
            shared: names,
            ..self
        }
    }

    /// With `code`, the module's native code, which
    /// `oxeon_runtime::Runtime::precompile` made of it with this plugin's
    /// [`OxeonPlugin::runtime`] settings.
    ///
    /// # Safety
    ///
    /// The code is run as it is (Wasmtime checks only its version, settings
    /// and platform): it must come from as trusted a place as the game's
    /// own executable, and be made from `module`.
    pub unsafe fn with_code(self, code: Arc<[u8]>) -> Self {
        LoadGameModule {
            code: Some(code),
            ..self
        }
    }
}

/// Gives the mod loaded from `source` the operating system as `os` allows,
/// as a game's own module has it ([`LoadGameModule`]), or, with `None`,
/// takes it away. For the editor, whose plugins the user granted the
/// machine's grants (docs/EDITOR.md, "Grants"); every other mod reaches
/// none. It applies when the source's module is next loaded: set it before
/// adding the source or changing its module. A source removed keeps no
/// grants.
#[cfg(all(feature = "os", not(target_arch = "wasm32")))]
pub fn set_mod_os(
    world: &mut bevy_ecs::world::World,
    source: AssetId<OxeonSource>,
    os: Option<oxeon_runtime::OsGrants>,
) {
    let mut grants = world.get_resource_or_init::<GameGrants>();
    match os {
        Some(os) => {
            grants.0.insert(
                source,
                GameModule {
                    os: Arc::new(os),
                    code: None,
                },
            );
        }
        None => {
            grants.0.remove(&source);
        }
    }
}

/// The game's modules ([`LoadGameModule`]), by source: a source not listed
/// is a mod, which reaches no operating system.
#[derive(Resource, Default)]
struct GameGrants(HashMap<AssetId<OxeonSource>, GameModule>);

/// A game's module's grants, and its native code if it came with it.
#[derive(Clone)]
#[cfg_attr(
    not(all(feature = "os", not(target_arch = "wasm32"))),
    allow(dead_code)
)]
struct GameModule {
    os: Arc<oxeon_runtime::OsGrants>,
    code: Option<Arc<[u8]>>,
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
    /// keeps running. `errors` are the errors as one line each
    /// (`path:line:col: error[E0308]: ..`); `diagnostics` the errors
    /// themselves, for a game's own UI: their spans are in `source`, and
    /// [`Diagnostic::render`](diagnostics::Diagnostic::render) shows one as
    /// the terminal does, its code as rustc's (`oxeon explain` and the error
    /// index on oxeon.dev say what it means).
    CompileFailed {
        name: String,
        errors: Vec<String>,
        diagnostics: Vec<diagnostics::Diagnostic>,
        source: String,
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

/// Why a mod doesn't load into a game built without the `compiler` feature.
#[cfg(not(feature = "compiler"))]
const NO_COMPILER: &str = "this game can't compile mods: it was built without Oxeon's compiler (the `oxeon` crate's `compiler` feature), and loads only its own module, compiled ahead of time";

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
            module: None,
            name: Some(name.clone()),
            shared: Vec::new(),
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

/// Applies [`LoadGameModule`]: adds the module as a source of its own, or
/// replaces the one of that name, and keeps its grants.
#[cfg(all(feature = "os", not(target_arch = "wasm32")))]
fn apply_game_modules(
    mut commands: Commands,
    mut loads: MessageReader<LoadGameModule>,
    mut sources: ResMut<Assets<OxeonSource>>,
    mut mods: ResMut<SourceMods>,
    mut grants: ResMut<GameGrants>,
) {
    for LoadGameModule {
        name,
        module,
        os,
        code,
        shared,
    } in loads.read()
    {
        let game = GameModule {
            os: Arc::new(os.clone()),
            code: code.clone(),
        };
        if let Some((handle, _)) = mods.0.get(name)
            && let Some(mut existing) = sources.get_mut(handle)
        {
            grants.0.insert(handle.id(), game);
            existing.module = Some(module.clone());
            existing.shared = shared.clone();
            continue;
        }
        let handle = sources.add(OxeonSource {
            source: String::new(),
            module: Some(module.clone()),
            name: Some(name.clone()),
            shared: shared.clone(),
        });
        grants.0.insert(handle.id(), game);
        let entity = commands.spawn(OxeonMod(handle.clone())).id();
        mods.0.insert(name.clone(), (handle, entity));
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
    mods: Res<LoadedMods>,
    mut pending: ResMut<PendingMods>,
    // (Added with the first mod: Bevy keeps resources as entities, so one
    // more changes the order a game's queries list entities in, which a
    // game without mods shouldn't see; `examples/ecs.rs --native` lists
    // its unit first.)
    shared: Option<Res<components::SharedTypes>>,
    mut commands: Commands,
    mut reports: MessageWriter<ModReport>,
    #[cfg_attr(not(feature = "compiler"), allow(unused_variables))] overflow: Res<OverflowChecks>,
    mut grants: Option<ResMut<GameGrants>>,
) {
    let mut shared = shared.as_deref().cloned();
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
                if mods.0.contains_key(id) {
                    pending.0.push(Pending::Remove(*id));
                }
                changed.retain(|c| c != id);
                if let Some(grants) = &mut grants {
                    grants.0.remove(id);
                }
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
        // A mod: it reaches the game, never the operating system.
        #[cfg(feature = "compiler")]
        let options = oxeon_compiler::Options {
            file: Some(path.clone()),
            target: oxeon_compiler::Target::Mod,
            overflow_wraps: !overflow.0,
            ..Default::default()
        };
        // The game's own module reaches the operating system, as its
        // grants allow; a mod never does.
        let game = grants.as_ref().and_then(|g| g.0.get(&id).cloned());
        let os = game.as_ref().map(|g| g.os.clone());
        // A module compiled ahead of time: its metadata, for this game's
        // bindings; otherwise, the source compiled.
        let result = match &source.module {
            Some(module) => match oxeon_compiler::sandbox::refuse_os_imports(module)
                .filter(|_| os.is_none())
            {
                Some(refused) => Err(vec![refused]),
                None => oxeon_compiler::metadata::load(module, &bindings.prelude).map_err(|e| {
                    vec![oxeon_compiler::Diagnostic::error(
                        e,
                        oxeon_compiler::Span::default(),
                    )]
                }),
            },
            #[cfg(feature = "compiler")]
            None => on_compiler_stack(|| {
                oxeon_compiler::compile_with_options(&source.source, &bindings.prelude, &options)
            }),
            #[cfg(not(feature = "compiler"))]
            None => Err(vec![oxeon_compiler::Diagnostic::error(
                NO_COMPILER.to_owned(),
                oxeon_compiler::Span::default(),
            )]),
        };
        // A dependency's shared type only from a dependency it was built
        // with (the compiler writes them, but a module compiled ahead of
        // time could claim any).
        let result = result.and_then(|c| match oxeon_compiler::undeclared_shared(&c) {
            Some((name, krate)) => Err(vec![oxeon_compiler::Diagnostic::error(
                format!(
                    "`{}` is a type shared by the mods depending on `{krate}`, which isn't one of this mod's dependencies",
                    oxeon_compiler::shown_type_names(&name)
                ),
                oxeon_compiler::Span::default(),
            )]),
            None => Ok(c),
        });
        // And, for a module compiled ahead of time, only the dependencies
        // whoever handed it over allows (`OxeonSource::shared`): the game
        // for its mods, `oxeon` for the game's own module. (A source
        // compiled here has only the loader's, which the compiler writes.)
        let result = result.and_then(|c| {
            if source.module.is_none() {
                return Ok(c);
            }
            let by = if game.is_some() {
                "whoever loaded the game's module didn't hand over with it (`LoadGameModule::sharing`)"
            } else if source.name.is_none() {
                "this game doesn't allow for mods compiled ahead of time (`OxeonPlugin::precompiled_shared`)"
            } else {
                "whoever added the module didn't allow (`OxeonSource::shared`)"
            };
            match oxeon_compiler::unallowed_shared(&c, &source.shared) {
                Some(krate) => Err(vec![oxeon_compiler::Diagnostic::error(
                    format!(
                        "it uses the types shared by the mods depending on `{krate}`, which {by}"
                    ),
                    oxeon_compiler::Span::default(),
                )]),
                None => Ok(c),
            }
        });
        let compiled = match result {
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
                    diagnostics: errors,
                    source: source.source.clone(),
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
                && schedule != "Startup"
                && systems::schedule(schedule).is_none()
            {
                bevy_log::warn!(
                    "{path}: `{}` uses the schedule `{schedule}`, which mods can't use yet",
                    s.name
                );
            }
        }
        let loaded = match &game {
            #[cfg(feature = "compiler")]
            None => runtime.0.load(&compiled.wasm),
            #[cfg(all(feature = "os", not(target_arch = "wasm32")))]
            Some(GameModule {
                os,
                code: Some(code),
            }) => runtime.0.load_program_precompiled(code, &compiled.wasm, os),
            #[cfg(all(feature = "os", feature = "compiler", not(target_arch = "wasm32")))]
            Some(GameModule { os, code: None }) => runtime.0.load_program(&compiled.wasm, os),
            #[cfg(not(feature = "compiler"))]
            _ => Err(oxeon_runtime::RuntimeError::Compile(NO_COMPILER.to_owned())),
            #[cfg(all(
                feature = "compiler",
                not(all(feature = "os", not(target_arch = "wasm32")))
            ))]
            Some(_) => unreachable!("only `LoadGameModule` gives grants"),
        };
        let module = match loaded {
            Ok(module) => module,
            Err(e) => {
                bevy_log::error!("{path}: {e}");
                reports.write(ModReport::CompileFailed {
                    name: path.clone(),
                    errors: vec![e.to_string()],
                    diagnostics: vec![diagnostics::Diagnostic::error(
                        e.to_string(),
                        diagnostics::Span::default(),
                    )],
                    source: source.source.clone(),
                    kept_previous: mods.0.contains_key(&id),
                });
                continue;
            }
        };
        // Its layouts, checked as the game relies on when it copies values
        // in and out (a module compiled ahead of time was checked when it
        // loaded; one compiled here is checked all the same).
        let layouts = match oxeon_compiler::layout::Layouts::new(
            compiled
                .layouts
                .iter()
                .chain(compiled.types.iter().map(|t| &t.layout))
                .cloned(),
        ) {
            Ok(layouts) => layouts,
            Err(e) => {
                bevy_log::error!("{path}: {e}");
                reports.write(ModReport::CompileFailed {
                    name: path.clone(),
                    errors: vec![e.clone()],
                    diagnostics: vec![diagnostics::Diagnostic::error(
                        e,
                        diagnostics::Span::default(),
                    )],
                    source: source.source.clone(),
                    kept_previous: mods.0.contains_key(&id),
                });
                continue;
            }
        };
        // Its dependencies' types it shares with the other mods: laid out
        // as theirs, or refused; held for it from here (a failure below
        // drops the reservation, giving them back).
        let registry = shared.get_or_insert_with(|| {
            let registry = components::SharedTypes::default();
            commands.insert_resource(registry.clone());
            registry
        });
        let reservation = match registry.reserve(&path, &layouts) {
            Ok(reservation) => reservation,
            Err(e) => {
                bevy_log::error!("{path}: {e}");
                reports.write(ModReport::CompileFailed {
                    name: path.clone(),
                    errors: vec![e.clone()],
                    diagnostics: vec![diagnostics::Diagnostic::error(
                        e,
                        diagnostics::Span::default(),
                    )],
                    source: source.source.clone(),
                    kept_previous: mods.0.contains_key(&id),
                });
                continue;
            }
        };
        // The game's methods it calls: the game's, with the same
        // arguments and result.
        let resolved = match methods::resolve(&bindings.methods, &compiled.methods, &layouts) {
            Ok(resolved) => resolved,
            Err(e) => {
                bevy_log::error!("{path}: {e}");
                reports.write(ModReport::CompileFailed {
                    name: path.clone(),
                    errors: vec![e.clone()],
                    diagnostics: vec![diagnostics::Diagnostic::error(
                        e,
                        diagnostics::Span::default(),
                    )],
                    source: source.source.clone(),
                    kept_previous: mods.0.contains_key(&id),
                });
                continue;
            }
        };
        bevy_log::info!("loaded {path} ({} system(s))", compiled.systems.len());
        reports.write(ModReport::Loaded {
            name: path.clone(),
            // Each once, though it runs in two schedules.
            systems: compiled.systems.iter().fold(Vec::new(), |mut names, s| {
                if !names.contains(&s.name) {
                    names.push(s.name.clone());
                }
                names
            }),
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
        // A version compiled earlier and not installed yet is superseded:
        // dropped, its reservation with it.
        pending
            .0
            .retain(|p| !matches!(p, Pending::Install { id: other, .. } if *other == id));
        pending.0.push(Pending::Install {
            id,
            path,
            compiled: Box::new(compiled),
            layouts,
            module,
            methods: resolved,
            os,
            shared: reservation,
        });
    }
}

/// Counts frames, and starts the mods' messages' frame.
fn new_frame(
    mut frame: ResMut<systems::ModFrame>,
    mut messages: ResMut<messages::ModMessages>,
    mut triggers: ResMut<events::ModTriggers>,
    editor_plugins: Option<Res<editor::EditorPlugins>>,
) {
    frame.0 += 1;
    if let Some(plugins) = editor_plugins {
        plugins.new_frame(frame.0);
    }
    messages.new_frame();
    triggers.new_frame();
}

/// Loads what [`compile_mods`] compiled: removes the previous version's
/// systems, runs `plugin` and the `Startup` systems, and adds the others to
/// their schedules.
fn install_mods(world: &mut World) {
    let pending = std::mem::take(&mut world.resource_mut::<PendingMods>().0);
    let restart = world.resource::<RestartOnReload>().0;
    for p in pending {
        match p {
            Pending::Remove(id) => {
                if let Some(old) = world.resource_mut::<LoadedMods>().0.remove(&id) {
                    uninstall(world, &old);
                    editor::unloaded(world, &old.m.path);
                    old.m.status.remove(&old.m.path);
                    reflect::unregister(world, &old.m.path);
                    // (First, so its shared resources go unless another
                    // mod uses them.)
                    if let Some(shared) = world.get_resource::<components::SharedTypes>() {
                        shared.remove(&old.m.path);
                    }
                    if restart {
                        restart_mod(world, &old.m.path);
                    } else {
                        components::remove_mod_resources(world, &old.m.path);
                    }
                    // (Not while another version under the same path is
                    // loaded: an install may run before the old one's
                    // removal, and shares its count.)
                    let reloaded = world
                        .resource::<LoadedMods>()
                        .0
                        .values()
                        .any(|other| other.m.path == old.m.path);
                    if !reloaded {
                        components::KeptBytes::forget_mod(world, &old.m.path);
                    }
                }
            }
            Pending::Install {
                id,
                path,
                compiled,
                layouts,
                module,
                methods,
                os,
                shared,
            } => {
                // The handles it holds stay good across a reload. A new
                // mod's table starts with the handles every mod is given.
                let mut handles = Arc::new(handles::HandleTable::with_given(
                    &world.resource::<OxeonBindings>().given,
                ));
                if let Some(old) = world.resource_mut::<LoadedMods>().0.remove(&id) {
                    uninstall(world, &old);
                    // An editor plugin's: before the new version's
                    // `plugin` and `Startup` systems run.
                    editor::unloaded(world, &old.m.path);
                    if restart {
                        restart_mod(world, &old.m.path);
                    } else {
                        handles = old.m.handles.clone();
                    }
                }
                // Its shared types are the mod's now; a shared resource
                // the previous version used and no mod does any more goes.
                let dropped = shared.install();
                components::remove_unused_shared_resources(world, &dropped);
                let loaded = Loaded {
                    compiled: *compiled,
                    layouts,
                    module,
                    methods,
                    os,
                };
                let installed = install(world, path, loaded, handles);
                world.resource_mut::<LoadedMods>().0.insert(id, installed);
            }
        }
    }
}

/// Drops in each mod what its closure observers captured, those the game
/// despawned since (a mod's own despawns drop them as they apply).
fn drop_captures(world: &mut World) {
    let mods: Vec<Arc<bridge::LoadedMod>> = world
        .resource::<LoadedMods>()
        .0
        .values()
        .map(|i| i.m.clone())
        .collect();
    for m in mods {
        captures::run_drops(world, &m);
    }
}

/// Takes a mod's systems out of their schedules.
fn uninstall(world: &mut World, old: &Installed) {
    for observer in &old.observers {
        world.despawn(*observer);
    }
    // Those of entities (gone with the entity, if it's gone).
    // (`None` from now: a call of the old version applying later adds
    // none.)
    let observing = old.m.entity_observers.lock().unwrap().take();
    for observer in observing.into_iter().flatten() {
        if let Ok(e) = world.get_entity_mut(observer) {
            e.despawn();
        }
    }
    // Their closures' captures, and its systems' `Local`s with an
    // `impl Drop`, dropped in the old version while its `Arc`s are there.
    // (Removing its systems, below, drops them in Bevy: the other
    // `Local`s go then, no longer counted, `Locals`' `Drop`.)
    captures::drop_locals(&old.m);
    captures::run_drops(world, &old.m);
    captures::let_go_drops(world, &old.m);
    // (What's left of its `Arc`s goes with it.)
    old.m.arcs.clear();
    for label in &old.schedules {
        let _ = world.try_schedule_scope(*label, |world, schedule| {
            let _ = schedule.remove_systems_in_set(
                systems::ModSet(old.m.path.clone()),
                world,
                bevy_ecs::schedule::ScheduleCleanupPolicy::RemoveSystemsOnly,
            );
        });
    }
}

/// A compiled mod, loaded and checked, for [`install`].
struct Loaded {
    compiled: oxeon_compiler::Compiled,
    layouts: oxeon_compiler::layout::Layouts,
    module: oxeon_runtime::LoadedModule,
    methods: Vec<methods::Resolved>,
    os: Option<Arc<oxeon_runtime::OsGrants>>,
}

fn install(
    world: &mut World,
    path: String,
    loaded: Loaded,
    handles: Arc<handles::HandleTable>,
) -> Installed {
    let Loaded {
        compiled,
        layouts,
        module,
        methods,
        os,
    } = loaded;
    let runtime = world.resource::<OxeonRuntime>().0.clone();
    let bindings = world.resource::<OxeonBindings>().clone();
    let registry = world.resource::<AppTypeRegistry>().clone();
    let cap = components::KeptBytes::cap(runtime.config().max_memory_bytes);
    reflect::register(world, &path, &compiled.types, &layouts, cap);
    // What the mod's commands name, resolved now, while the world can
    // register the mod's components.
    let mut components_used = HashMap::new();
    let mut message_fns = HashMap::new();
    let mut message_types = HashMap::new();
    let mut event_fns = HashMap::new();
    for name in &compiled.command_components {
        // The game's events it triggers.
        if let Some(type_id) = bindings.events.get(name) {
            let fns = world
                .get_resource::<events::EventFnsMap>()
                .and_then(|f| f.0.get(type_id).copied())
                .map(|fns| (*type_id, fns))
                .ok_or_else(|| {
                    format!(
                        "`{name}` is one of the game's events in its bindings, but the game didn't expose it (`expose_event_to_mods`)"
                    )
                });
            event_fns.insert(name.clone(), fns);
            continue;
        }
        if let Some(&type_id) = bindings.messages.get(name) {
            message_types.insert(name.clone(), type_id);
            if let Some(fns) = world
                .get_resource::<messages::MessageFnsMap>()
                .and_then(|f| f.0.get(&type_id).copied())
            {
                message_fns.insert(name.clone(), fns);
            }
            continue;
        }
        let resolved = components::ComponentRef::resolve(
            world,
            &registry.read(),
            &bindings,
            &path,
            &layouts,
            name,
        );
        components_used.insert(name.clone(), resolved);
    }
    // The game's messages the mod reads, too.
    for s in &compiled.systems {
        for p in &s.params {
            if let oxeon_compiler::SystemParam::Messages { ty, .. } = p
                && let Some(&type_id) = bindings.messages.get(ty)
                && let Some(fns) = world
                    .get_resource::<messages::MessageFnsMap>()
                    .and_then(|f| f.0.get(&type_id).copied())
            {
                message_fns.insert(ty.clone(), fns);
                message_types.insert(ty.clone(), type_id);
            }
        }
    }
    let asset_types = compiled
        .command_components
        .iter()
        .filter_map(|name| Some((name.clone(), *bindings.assets.get(name)?)))
        .collect();
    let kept_bytes = components::KeptBytes::of_mod(world, &path);
    let m = Arc::new(LoadedMod {
        path: path.clone(),
        runtime,
        module,
        pool: Mutex::new(bridge::Pool::default()),
        pool_free: std::sync::Condvar::new(),
        max_instances: world.resource::<InstancesPerMod>().0,
        systems: compiled.systems.clone(),
        layouts,
        command_components: compiled.command_components,
        observed: compiled.observed,
        observes: std::sync::OnceLock::new(),
        entity_observers: Mutex::new(Some(Vec::new())),
        observer_counts: Default::default(),
        capture_drops: Default::default(),
        locals: Default::default(),
        system_captures: Default::default(),
        kept_bytes: kept_bytes.clone(),
        arcs: captures::ArcShared::new(kept_bytes),
        components: components_used,
        message_fns,
        message_types,
        event_fns,
        log_sites: compiled.log_sites,
        has_plugin: compiled
            .functions
            .iter()
            .any(|f| f.name == "plugin" && f.params.len() == 1),
        health: Mutex::new(bridge::Health::default()),
        fuel_per_frame: world.resource::<FuelPerFrame>().0,
        frame_fuel: Mutex::new((0, 0)),
        editor_frame: Mutex::default(),
        status: world.resource::<ModStatus>().clone(),
        asset_types,
        handles,
        methods: methods.into(),
        os,
    });
    m.publish(&bridge::Health::default());
    // A plugin of the editor's: its commands' handlers run in it.
    if let Some(plugins) = world.get_resource::<editor::EditorPlugins>() {
        plugins.loaded(&m);
    }
    let observes = events::entity_observers(world, &bindings, &m);
    let _ = m.observes.set(observes);
    let mut installed = Installed {
        m: m.clone(),
        observers: Vec::new(),
        schedules: Vec::new(),
    };
    let frame = world.resource::<systems::ModFrame>().0;
    if m.has_plugin
        && let Err(e) = bridge::run_plugin(world, &m)
    {
        // Nothing runs without its `plugin`.
        report(world, &m, "plugin", e, frame);
        return installed;
    }
    for info in m.systems.iter() {
        if info.schedule.as_deref() != Some(oxeon_compiler::OBSERVER) {
            continue;
        }
        match observe(world, &bindings, &m, info) {
            Ok(entity) => installed.observers.push(entity),
            Err(e) => {
                let policy = world.resource::<ModFailurePolicy>().clone();
                match systems::decide(&m, &info.name, e.into(), &policy, frame) {
                    Ok(failure) => {
                        world.write_message(ModReport::Failed(failure));
                    }
                    Err(panic) => std::panic::panic_any(panic),
                }
            }
        }
    }
    // `Startup` systems run now, in order, before the mod's first frame;
    // its observers are there already, as a Rust plugin's are.
    for info in m.systems.iter() {
        if info.schedule.as_deref() != Some("Startup") {
            continue;
        }
        let mut system = systems::build(world, &bindings, &m, info);
        system.initialize(world);
        let _ = system.run((), world);
    }
    for info in m.systems.iter() {
        let Some(label) = info.schedule.as_deref().and_then(systems::schedule) else {
            continue;
        };
        let system = systems::build(world, &bindings, &m, info);
        let mut config = system
            .in_set(ModSystems)
            .in_set(systems::ModSet(path.clone()))
            .in_set(systems::ModSystemSet(path.clone(), info.name.clone()));
        for first in &info.after {
            config = config.after(systems::ModSystemSet(path.clone(), first.clone()));
        }
        world
            .resource_mut::<bevy_ecs::schedule::Schedules>()
            .add_systems(label, config);
        if !installed.schedules.contains(&label) {
            installed.schedules.push(label);
        }
    }
    installed
}

/// Adds the mod's observer `info` (one `plugin` adds) for the event type
/// it takes.
fn observe(
    world: &mut World,
    bindings: &OxeonBindings,
    m: &Arc<LoadedMod>,
    info: &oxeon_compiler::SystemInfo,
) -> Result<Entity, String> {
    let observer =
        events::Observes::of(world, bindings, m, info)?.observer(world, bindings, m, info, None);
    Ok(world.spawn(observer).id())
}

/// Reports a failure outside a system (in `plugin`), or panics with it.
fn report(world: &mut World, m: &LoadedMod, system: &str, e: failures::CallFailure, frame: u64) {
    let policy = world.resource::<ModFailurePolicy>().clone();
    let failed = systems::decide(m, system, e, &policy, frame);
    // `plugin` failing stops the mod whatever the policy says.
    {
        let mut health = m.health.lock().expect("not poisoned");
        health.disabled = true;
        m.publish(&health);
    }
    match failed {
        Ok(failure) => {
            world.write_message(ModReport::Failed(failure));
        }
        Err(panic) => std::panic::panic_any(panic),
    }
}

/// The stack the compiler runs on, as the `oxeon` command's: its passes
/// recurse over the mod and the library, and a game's main thread may be
/// small (Windows gives 1 MiB, which a debug build of the compiler needs
/// nearly all of).
#[cfg(all(feature = "compiler", not(target_arch = "wasm32")))]
const COMPILER_STACK: usize = 64 << 20;

/// Runs `f` (a compile) on a thread of its own with [`COMPILER_STACK`].
#[cfg(all(feature = "compiler", not(target_arch = "wasm32")))]
fn on_compiler_stack<T: Send>(f: impl FnOnce() -> T + Send) -> T {
    std::thread::scope(|scope| {
        match std::thread::Builder::new()
            .name("oxeon-compile".to_owned())
            .stack_size(COMPILER_STACK)
            .spawn_scoped(scope, f)
            .expect("a thread for the compiler")
            .join()
        {
            Ok(value) => value,
            Err(panic) => std::panic::resume_unwind(panic),
        }
    })
}

/// In a browser, on the thread there is.
#[cfg(all(feature = "compiler", target_arch = "wasm32"))]
fn on_compiler_stack<T>(f: impl FnOnce() -> T) -> T {
    f()
}
