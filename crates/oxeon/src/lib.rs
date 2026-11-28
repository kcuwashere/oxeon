//! Oxeon: a Rust-like scripting language for modding Bevy games.
//!
//! Mods are `.ox` files loaded through Bevy's asset system, compiled to
//! WebAssembly and run sandboxed in Wasmtime. They use Bevy's own ECS and
//! reflection: components, resources and systems in a mod look like Bevy
//! code.
//!
//! ```no_run
//! use bevy_app::{App, Startup};
//! use bevy_asset::{AssetPlugin, AssetServer};
//! use bevy_ecs::prelude::*;
//! use oxeon::prelude::*;
//!
//! fn load_mods(mut commands: Commands, assets: Res<AssetServer>) {
//!     commands.spawn(OxeonMod(assets.load("mods/regen.ox")));
//! }
//!
//! App::new()
//!     .add_plugins((bevy_app::TaskPoolPlugin::default(), AssetPlugin::default()))
//!     .add_plugins(OxeonPlugin::default())
//!     .add_systems(Startup, load_mods)
//!     .run();
//! ```
//!
//! **Status:** mods are loaded and compiled, but not yet executed.
//! See `docs/ROADMAP.md`.

mod asset;

pub use asset::{OxeonSource, OxeonSourceLoader};

use bevy_app::{App, Plugin, Update};
use bevy_asset::prelude::*;
use bevy_ecs::prelude::*;
use bevy_reflect::Reflect;
use oxeon_runtime::{Runtime, RuntimeConfig};

pub mod prelude {
    pub use crate::{OxeonMod, OxeonPlugin, OxeonSource};
}

/// Adds Oxeon mod loading to a Bevy app. Requires Bevy's `AssetPlugin`.
#[derive(Default)]
pub struct OxeonPlugin {
    pub runtime: RuntimeConfig,
}

impl Plugin for OxeonPlugin {
    fn build(&self, app: &mut App) {
        let runtime =
            Runtime::new(self.runtime.clone()).expect("failed to create the Oxeon runtime");
        app.insert_resource(OxeonRuntime(runtime))
            .init_asset::<OxeonSource>()
            .register_asset_loader(OxeonSourceLoader)
            .register_type::<OxeonMod>()
            .add_systems(Update, report_loaded_mods);
    }
}

/// The shared Wasmtime engine used for every mod.
#[derive(Resource, Clone)]
pub struct OxeonRuntime(pub Runtime);

/// Marks an entity as an Oxeon mod, backed by a `.ox` source asset.
#[derive(Component, Reflect, Clone)]
pub struct OxeonMod(pub Handle<OxeonSource>);

/// Placeholder until mods run: logs each mod once its asset is ready.
fn report_loaded_mods(
    mut events: MessageReader<AssetEvent<OxeonSource>>,
    sources: Res<Assets<OxeonSource>>,
) {
    for event in events.read() {
        if let AssetEvent::LoadedWithDependencies { id } = event
            && let Some(source) = sources.get(*id)
        {
            bevy_log::info!("oxeon: loaded mod ({} bytes of wasm)", source.wasm.len());
        }
    }
}
