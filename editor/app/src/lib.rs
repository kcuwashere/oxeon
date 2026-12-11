//! The editor's Bevy app (docs/EDITOR.md, "Running in the editor"): it owns
//! the core's [`Editor`] as a resource, adds [`OxeonPlugin`] with limits of
//! the editor's own, and at start loads every plugin in `Plugins.lock` as a
//! mod, each checked again by the core ([`Editor::plugin_package`]: its API
//! level, grants that grew, the package at its place). A refused plugin is
//! reported ([`PluginRefused`]) and not run. No editor calls and no UI yet:
//! a plugin runs as a game's mod does, its `plugin(app)` adding its systems
//! to the editor's world.

use std::path::Path;
use std::time::Duration;

use bevy_app::{App, Startup, TaskPoolPlugin};
use bevy_asset::{AssetPlugin, Assets};
use bevy_ecs::message::{Message, Messages};
use bevy_ecs::prelude::*;
use bevy_time::TimePlugin;
use oxeon::{
    FailureAction, ModFailurePolicy, ModReport, OxeonBindings, OxeonMod, OxeonPlugin, OxeonSource,
};
use oxeon_editor::{ApiError, Editor, Plugin};
use oxeon_runtime::{Capabilities, RuntimeConfig};

/// The fuel one call of a plugin's (a system, an observer, its `plugin`)
/// may use: roughly, how many instructions it may run.
pub const FUEL_PER_CALL: u64 = 10_000_000;

/// The fuel all of one plugin's calls in a frame may use together.
pub const FUEL_PER_FRAME: u64 = 50_000_000;

/// The most memory a plugin may use.
pub const MEMORY_PER_PLUGIN: usize = 32 << 20;

/// The longest one call of a plugin's may run, however it spends its fuel.
pub const CALL_TIME_LIMIT: Duration = Duration::from_millis(250);

/// The editor's core, as the app's resource.
#[derive(Resource)]
pub struct Core(pub Editor);

/// The plugins loaded at start, with the grants the user approved that
/// they still ask for, in `Plugins.lock`'s order. A plugin listed here may
/// still fail to compile or load: [`ModReport`] says, under its name.
#[derive(Resource, Default, Debug)]
pub struct LoadedPlugins(pub Vec<Plugin>);

/// A plugin in `Plugins.lock` the core refused at start: it isn't run.
/// `plugin` is `None` when `Plugins.lock` itself can't be read.
#[derive(Message, Clone, Debug, PartialEq)]
pub struct PluginRefused {
    pub plugin: Option<String>,
    pub error: ApiError,
}

/// [`OxeonPlugin`] as the editor runs plugins: fuel, memory and time limits
/// of its own, separate from a game's mods'; a system that fails is
/// disabled with a report, so a broken plugin can't stop the editor; and no
/// `assets` capability, as plugins have no asset folder (they're refused
/// the operating system, as every mod is).
pub fn oxeon_plugin() -> OxeonPlugin {
    OxeonPlugin {
        runtime: RuntimeConfig {
            fuel_per_instance: FUEL_PER_CALL,
            max_memory_bytes: MEMORY_PER_PLUGIN,
            call_time_limit: Some(CALL_TIME_LIMIT),
            capabilities: Capabilities {
                assets: false,
                ..Capabilities::ALL
            },
            ..RuntimeConfig::default()
        },
        failure_policy: ModFailurePolicy::Always(FailureAction::DisableSystem),
        fuel_per_frame: Some(FUEL_PER_FRAME),
        // One instance: its memory is the plugin's whole.
        instances_per_mod: 1,
        restart_on_reload: true,
        ..OxeonPlugin::default()
    }
}

/// The editor's app around `editor`, headless: run it with [`App::run`], or
/// step it with [`App::update`] after [`App::finish`] and
/// [`App::cleanup`]. Its first frame loads the installed plugins.
pub fn app(editor: Editor) -> App {
    let mut app = App::new();
    app.add_plugins((
        TaskPoolPlugin::default(),
        TimePlugin,
        AssetPlugin::default(),
        oxeon_plugin(),
    ))
    .insert_resource(Core(editor))
    .init_resource::<LoadedPlugins>()
    .add_message::<PluginRefused>()
    .add_systems(Startup, load_plugins);
    app
}

/// Loads every plugin in `Plugins.lock`, each checked again by the core.
/// (Without a configuration folder there are none.)
fn load_plugins(world: &mut World) {
    let core = &world.resource::<Core>().0;
    let installed = match core.installed() {
        Ok(installed) => installed,
        Err(error) if error.code == "no_config" => return,
        Err(error) => {
            refuse(world, None, error);
            return;
        }
    };
    let checked: Vec<_> = installed
        .iter()
        .map(|entry| (entry.name.clone(), core.plugin_package(&entry.name)))
        .collect();
    let prelude = world.resource::<OxeonBindings>().prelude.clone();
    for (name, checked) in checked {
        let package = match checked {
            Ok(package) => package,
            Err(error) => {
                refuse(world, Some(name), error);
                continue;
            }
        };
        let module = match compile(&package.dir, &prelude) {
            Ok(module) => module,
            Err(failed) => {
                for line in &failed.errors {
                    bevy_log::error!("{line}");
                }
                world.write_message(ModReport::CompileFailed {
                    name,
                    errors: failed.errors,
                    diagnostics: failed.diagnostics,
                    source: failed.source,
                    kept_previous: false,
                });
                continue;
            }
        };
        let handle = world
            .resource_mut::<Assets<OxeonSource>>()
            .add(OxeonSource {
                source: String::new(),
                module: Some(module),
                name: Some(name),
            });
        world.spawn(OxeonMod(handle));
        world.resource_mut::<LoadedPlugins>().0.push(package.plugin);
    }
}

fn refuse(world: &mut World, plugin: Option<String>, error: ApiError) {
    match &plugin {
        Some(name) => bevy_log::error!("plugin `{name}` isn't loaded: {error}"),
        None => bevy_log::error!("no plugin is loaded: {error}"),
    }
    world
        .resource_mut::<Messages<PluginRefused>>()
        .write(PluginRefused { plugin, error });
}

/// Why a plugin's package didn't compile: as [`ModReport::CompileFailed`]
/// gives it.
struct CompileFailed {
    errors: Vec<String>,
    diagnostics: Vec<oxeon::diagnostics::Diagnostic>,
    source: String,
}

impl CompileFailed {
    fn new(message: String) -> CompileFailed {
        CompileFailed {
            diagnostics: vec![oxeon::diagnostics::Diagnostic::error(
                message.clone(),
                oxeon::diagnostics::Span::default(),
            )],
            errors: vec![message],
            source: String::new(),
        }
    }
}

/// The plugin package in `dir` built into one module with its
/// dependencies, as `oxeon build` builds a mod package, against the
/// editor's bindings `prelude`, with its metadata (which `OxeonPlugin`
/// loads a module compiled ahead of time with).
fn compile(dir: &Path, prelude: &str) -> Result<Vec<u8>, CompileFailed> {
    let path = dir.join(oxeon_package::MANIFEST);
    let manifest = oxeon_package::Manifest::read(&path)
        .map_err(|e| CompileFailed::new(format!("{}: {e}", path.display())))?;
    // Its git dependencies as cached: loading a plugin fetches nothing.
    let project = oxeon_package::Project::load(dir, manifest)
        .map_err(|e| CompileFailed::new(e.to_string()))?;
    // The plugin is the project's first package (its own).
    let index = 0;
    let crates = project
        .crates(index, oxeon_package::Target::Lib)
        .map_err(|e| CompileFailed::new(e.to_string()))?
        .into_iter()
        .map(|s| oxeon_compiler::sources::Crate {
            name: s.name,
            root: s.root,
            dir: s.dir,
            deps: s.deps,
            text: s.text,
            modules: s.modules,
        })
        .collect::<Vec<_>>();
    let program = oxeon_compiler::sources::load(&crates, &oxeon_compiler::sources::Disk);
    let options = oxeon_compiler::Options {
        target: oxeon_compiler::Target::Mod,
        root: Some(project.root.clone()),
        experimental: project.experimental(index),
        overflow_wraps: !project.packages[index]
            .manifest
            .profile
            .overflow_checks
            .unwrap_or(true),
        ..Default::default()
    };
    let compiled =
        on_compiler_stack(|| oxeon_compiler::compile_program_with(&program, prelude, &options))
            .map_err(|errors| CompileFailed {
                errors: errors
                    .iter()
                    .map(|e| {
                        let (file, located) = program.map.locate(e);
                        located.render_plain(&file.path.display().to_string(), &file.text)
                    })
                    .collect(),
                diagnostics: errors,
                source: program.text.clone(),
            })?;
    Ok(oxeon_compiler::metadata::embed(&compiled, prelude))
}

/// The compiler's stack, as `OxeonPlugin` gives it.
const COMPILER_STACK: usize = 64 << 20;

/// Runs `f` (a compile) on a thread of its own with [`COMPILER_STACK`].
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
