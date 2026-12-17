//! The editor's Bevy app (docs/EDITOR.md, "Running in the editor"): it owns
//! the core's [`Editor`] as a resource, adds [`OxeonPlugin`] with limits of
//! the editor's own, and at start loads every plugin in `Plugins.lock` as a
//! mod, each checked again by the core ([`Editor::plugin_package`]: its API
//! level, grants that grew, the package at its place). A refused plugin is
//! reported ([`PluginRefused`]) and not run. A plugin runs as a game's mod
//! does, its `plugin(app)` adding its systems to the editor's world, and
//! its systems and observers make the editor's calls (the `editor`
//! library, over `oxeon_editor`) as the plugin, with its approved grants
//! ([`Core`]'s [`EditorHost`]). Their observers hear the core's events
//! ([`events`]). The UI is Bevy UI in the editor's world (`ui.rs`,
//! [`Frame`]): the core's frame, and a node per panel, which its plugin
//! fills; the command line takes keys ([`command_line`]) and shows its
//! answers in the centre, and [`window_app`] draws it all in a window.

use std::collections::HashMap;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use bevy_app::{App, Last, Startup, TaskPoolPlugin};
use bevy_asset::{AssetPlugin, Assets};
use bevy_ecs::message::{Message, Messages};
use bevy_ecs::prelude::*;
use bevy_time::TimePlugin;
use oxeon::editor::{EditorHost, EditorPlugins};
use oxeon::{
    FailureAction, ModFailurePolicy, ModReport, OxeonAppExt, OxeonBindings, OxeonMod, OxeonPlugin,
    OxeonSource,
};
use oxeon_editor::{Access, ApiError, Editor, Plugin, PluginCode, PluginPackage};
use oxeon_runtime::{Capabilities, RuntimeConfig};

pub mod command_line;
pub mod docks;
pub mod events;
mod mouse;
mod reload;
pub mod text_field;
mod theme;
mod ui;
mod window;
pub use command_line::CommandLine;
pub use mouse::{DockSizes, LINE_HEIGHT, MIN_CENTRE, MIN_DOCK, Mouse, SPLITTER};
pub use reload::{MAX_BUILDS, MAX_WATCHED_DEPTH, MAX_WATCHED_ENTRIES, WATCH_EVERY};
pub use theme::{Styled, Theme};
pub use ui::Frame;

/// The fuel one call of a plugin's (a system, an observer, its `plugin`)
/// may use: roughly, how many instructions it may run.
pub const FUEL_PER_CALL: u64 = 10_000_000;

/// The fuel all of one plugin's calls in a frame may use together.
pub const FUEL_PER_FRAME: u64 = 50_000_000;

/// The most memory a plugin may use.
pub const MEMORY_PER_PLUGIN: usize = 32 << 20;

/// The longest one call of a plugin's may run, however it spends its fuel.
pub const CALL_TIME_LIMIT: Duration = Duration::from_millis(250);

/// The longest a plugin's call waits on the machine: a connection, a
/// lookup, a read or write, accepting, or a child it runs (killed then).
/// Past it the call fails with `TimedOut`, so a plugin never holds the
/// editor's frame for longer (`oxeon_runtime::PluginBounds`). No wait
/// outlasts the call's [`CALL_TIME_LIMIT`] either: the call then fails as
/// one running too long does, at once.
pub const MACHINE_WAIT: Duration = Duration::from_secs(5);

/// The longest one call of a plugin's may stay suspended across frames,
/// its waits on the machine together (each one bound by [`MACHINE_WAIT`],
/// a call looping them isn't): past it the call is dropped (its child
/// killed) and fails with `TimedOut`, counted as any failure, so its
/// other systems, and other plugins' writing what it writes, run again
/// (`oxeon_runtime::PluginBounds::call_wait`, [`PluginBuild::call_wait`]).
pub const PENDING_CALL_LIMIT: Duration = Duration::from_secs(30);

/// How long the editor's start waits for one plugin's build, by default
/// ([`PluginBuild::deadline`]).
pub const BUILD_DEADLINE: Duration = Duration::from_secs(30);

/// How the app builds plugins at start, a resource: replace it before the
/// first frame to change it (`oxeon-editor --build-deadline <seconds>`).
#[derive(Resource, Clone, Debug)]
pub struct PluginBuild {
    /// How long start waits for each plugin's build (compiling it with its
    /// dependencies). A plugin not built by then isn't run, and is reported
    /// as refused with `build_timed_out`; the editor starts without it. The
    /// compile goes on in the background until it ends or the editor exits
    /// (a thread can't be stopped from outside), its result dropped.
    pub deadline: Duration,
    /// Tests only: the plugins whose compile first sleeps this long, so a
    /// test can have one outlast the deadline.
    #[doc(hidden)]
    pub slow_down: Vec<(String, Duration)>,
    /// Start without loading any plugin (`oxeon-editor --no-plugins`): the
    /// way back into an editor a plugin holds up or breaks. None is built,
    /// run or watched; `:plugins`, `:inspect`, `:install` and `:uninstall`
    /// still work, and what they change loads at the next start.
    pub no_plugins: bool,
    /// How long one call of a plugin's may stay suspended across frames
    /// ([`PENDING_CALL_LIMIT`]); tests shorten it.
    #[doc(hidden)]
    pub call_wait: Duration,
}

impl Default for PluginBuild {
    fn default() -> PluginBuild {
        PluginBuild {
            deadline: BUILD_DEADLINE,
            slow_down: Vec::new(),
            no_plugins: false,
            call_wait: PENDING_CALL_LIMIT,
        }
    }
}

/// The editor's core, as the app's resource: it answers plugins' calls,
/// each made as the plugin with the grants it was loaded with. (Its
/// `Default` stands in while a plugin's call has it: `EditorHost`.)
#[derive(Resource, Default)]
pub struct Core {
    pub editor: Editor,
    /// The plugins loaded, by name: what their calls are made as.
    running: HashMap<String, Plugin>,
    /// The plugins' new versions built, not swapped in yet, by name: what
    /// their calls are made as once they are ([`EditorHost::unloaded`]).
    /// Until then the old version runs with the old grants.
    reloading: HashMap<String, Plugin>,
}

impl Core {
    /// The plugin `name` as its calls are made now (its grants), if it's
    /// loaded.
    pub fn running(&self, name: &str) -> Option<&Plugin> {
        self.running.get(name)
    }
}

/// The source of the `editor` library plugins are built with (a crate of
/// its own, `editor`): the JSON value, `editor::call` and the typed calls.
/// It's the compiler's, so `oxeon check` and the language server know it.
pub const LIBRARY: &str = oxeon_compiler::sources::EDITOR_LIBRARY;

impl EditorHost for Core {
    fn call(&mut self, plugin: &str, request: &[u8]) -> Vec<u8> {
        let response = match self.running.get(plugin) {
            // (The host names only modules the app loaded as plugins.)
            None => Err(ApiError::new(
                "not_granted",
                format!("`{plugin}` isn't a plugin the editor loaded"),
            )),
            Some(plugin) => match serde_json::from_slice(request) {
                Ok(message) => self.editor.call_json_as(plugin, message),
                Err(e) => Err(ApiError::new(
                    "bad_call",
                    format!("the request isn't JSON: {e}"),
                )),
            },
        };
        let response = match response {
            Ok(value) => serde_json::json!({ "ok": value }),
            Err(error) => serde_json::json!({ "error": error }),
        };
        serde_json::to_vec(&response).unwrap_or_default()
    }

    /// Whether events are being delivered: an observer's call that waits
    /// on the machine is refused what makes events after its wait too.
    fn delivering(&self) -> bool {
        self.editor.delivering()
    }

    fn set_delivering(&mut self, delivering: bool) {
        self.editor.set_delivering(delivering);
    }

    /// The panels the plugin's calls made, in the world before the call's
    /// commands put its nodes under them.
    fn apply(world: &mut World) {
        ui::apply(world);
    }

    /// A plugin's old version is out of the world: its panels and
    /// commands go before the new version runs, which makes again those it
    /// wants, and the new version's grants are what its calls are made as
    /// from here on. Unloaded with no new version, it has none.
    fn unloaded(world: &mut World, plugin: &str) {
        let mut core = world.resource_mut::<Core>();
        core.editor.plugin_unloaded(plugin);
        match core.reloading.remove(plugin) {
            Some(new) => core.running.insert(plugin.to_owned(), new),
            None => core.running.remove(plugin),
        };
    }
}

/// Runs plugins' commands' handlers for the core: each in its plugin's
/// instance, as the plugin, with the core lent to it as to a system's call
/// (moved in and back, its `Default` standing in).
struct Handlers(EditorPlugins);

impl PluginCode for Handlers {
    fn has(&self, plugin: &str, function: &str) -> bool {
        self.0.has_handler(plugin, function)
    }

    fn run(&self, editor: &mut Editor, plugin: &Plugin, function: &str) -> Result<(), ApiError> {
        let core = Core {
            editor: std::mem::take(editor),
            running: HashMap::from([(plugin.name().to_owned(), plugin.clone())]),
            reloading: HashMap::new(),
        };
        let (result, core) = oxeon::editor::run_command(&self.0, plugin.name(), function, core);
        *editor = core.editor;
        result.map_err(|(code, message)| ApiError::new(code, message))
    }
}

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
            // `oxeon_editor`: only the editor gives it.
            editor_calls: true,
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
    ));
    editor_app(app, editor)
}

/// The editor's app around `editor` in a window ([`window`]): the frame
/// drawn, keys typed on the command line, clicks on plugins' buttons.
/// Otherwise as [`app`]; run it with [`App::run`].
pub fn window_app(editor: Editor) -> App {
    let mut app = App::new();
    window::plugins(&mut app);
    let mut app = editor_app(app, editor);
    window::add(&mut app);
    app
}

/// What [`app`] and [`window_app`] share, on `app`'s Bevy plugins.
fn editor_app(mut app: App, mut editor: Editor) -> App {
    app.add_plugins(oxeon_plugin())
        // Bevy UI for plugins (their panels' nodes), as a game gives mods,
        // but nothing else of Bevy's: no input (keys reach plugins as
        // commands, never as `ButtonInput`: what the user types on the
        // command line is theirs), and no sprites or cameras (plugins draw
        // in their panels alone).
        .register_type::<bevy_ui::Node>()
        .register_type::<bevy_ui::widget::Text>()
        .register_type::<bevy_text::TextColor>()
        .register_type::<bevy_text::TextFont>()
        .register_type::<bevy_ui::BackgroundColor>()
        .register_type::<bevy_ui::BorderColor>()
        .expose_bevy_ui_to_mods()
        // The current theme, `Res<editor::Theme>`.
        .expose_to_mods::<Theme>()
        .init_resource::<LoadedPlugins>()
        .init_resource::<PluginBuild>()
        .add_message::<PluginRefused>()
        .add_systems(Startup, load_plugins)
        .add_systems(Last, unload_uninstalled);
    events::add(&mut app);
    // Plugins' queries skip each other's panels, opened once they run.
    oxeon::OwnedByMod::isolate_queries(app.world_mut());
    // And their entities stay in their panels: a root node, or one under
    // a node of nobody's, would be laid out over the command line.
    oxeon::OwnedByMod::confine(app.world_mut());
    let config = editor.config_folder().map(Path::to_path_buf);
    let plugins = oxeon::editor::serve::<Core>(&mut app);
    editor.set_plugin_code(Arc::new(Handlers(plugins)));
    app.insert_resource(Core {
        editor,
        running: HashMap::new(),
        reloading: HashMap::new(),
    });
    theme::build(&mut app);
    ui::build(&mut app);
    command_line::build(&mut app);
    mouse::build(&mut app);
    text_field::build(&mut app);
    // After `mouse`: the saved sizes replace the first ones.
    docks::build(&mut app, config.as_deref());
    reload::add(&mut app);
    app
}

/// Loads every plugin in `Plugins.lock`, each checked again by the core
/// right before it's built, and built from what was checked ([`build`]).
/// (Without a configuration folder there are none.) A plugin in a folder
/// is watched from then on, loaded or not ([`reload`]).
fn load_plugins(world: &mut World) {
    if world.resource::<PluginBuild>().no_plugins {
        return;
    }
    let installed = match world.resource::<Core>().editor.installed() {
        Ok(installed) => installed,
        Err(error) if error.code == "no_config" => return,
        Err(error) => {
            refuse(world, None, error);
            return;
        }
    };
    let prelude = world.resource::<OxeonBindings>().prelude.clone();
    let how = world.resource::<PluginBuild>().clone();
    for entry in installed {
        let name = entry.name;
        // Before the check: a change from here on reloads it.
        reload::watch(world, &name, &entry.source);
        let checked = world.resource::<Core>().editor.plugin_package(&name);
        let package = match checked {
            Ok(package) => package,
            Err(error) => {
                refuse(world, Some(name), error);
                continue;
            }
        };
        let built = build(&package, &prelude, &how);
        built_plugin(world, name, package, built);
    }
}

/// Takes the plugins uninstalled (`:uninstall`) out of the world: their
/// calls are refused from now on (the core refused them since the
/// uninstall, and closed their panels and removed their commands then and
/// again here), they're no longer watched, and their
/// modules are removed, which the mods' plugin answers by taking their
/// systems and observers out (`EditorHost::unloaded` follows, with nothing
/// left to do).
fn unload_uninstalled(world: &mut World) {
    let names = world.resource_mut::<Core>().editor.take_uninstalled();
    if names.is_empty() {
        return;
    }
    for name in &names {
        reload::forget(world, name);
        let mut core = world.resource_mut::<Core>();
        core.running.remove(name);
        core.reloading.remove(name);
        world
            .resource_mut::<LoadedPlugins>()
            .0
            .retain(|p| p.name() != name);
    }
    let mut mods = world.query::<(Entity, &OxeonMod)>();
    let sources = world.resource::<Assets<OxeonSource>>();
    let gone: Vec<(Entity, bevy_asset::AssetId<OxeonSource>)> = mods
        .iter(world)
        .filter(|(_, m)| {
            sources
                .get(&m.0)
                .and_then(|s| s.name.as_ref())
                .is_some_and(|n| names.contains(n))
        })
        .map(|(entity, m)| (entity, m.0.id()))
        .collect();
    for (entity, id) in gone {
        world.despawn(entity);
        world.resource_mut::<Assets<OxeonSource>>().remove(id);
    }
    // Again, now that nothing of theirs runs: their calls since the
    // uninstall were refused, so this finds nothing unless a path around
    // that refusal appears; then it still leaves nothing of theirs.
    let mut core = world.resource_mut::<Core>();
    for name in &names {
        core.editor.plugin_unloaded(name);
    }
}

/// What a plugin's build gave, as the app takes it: a module, loaded as
/// the plugin `name` with `package`'s grants, reaching its `access` of
/// the machine (its new version, if it runs already), sharing the types of
/// its dependencies, as `package` has them (not as the module lists them);
/// otherwise the failure reported, an old version left running.
fn built_plugin(
    world: &mut World,
    name: String,
    package: PluginPackage,
    built: Result<Vec<u8>, BuildFailed>,
) {
    let shared = shared_names(&package.project);
    let PluginPackage {
        plugin,
        access,
        dir,
        ..
    } = package;
    let (access, dir) = (&access, &dir);
    let module = match built {
        Ok(module) => module,
        Err(BuildFailed::Refused(error)) => {
            refuse(world, Some(name), error);
            return;
        }
        Err(BuildFailed::Compile(failed)) => {
            for line in &failed.errors {
                bevy_log::error!("{line}");
            }
            let kept_previous = reload::source(world, &name).is_some();
            world.write_message(ModReport::CompileFailed {
                name,
                errors: failed.errors,
                diagnostics: failed.diagnostics,
                source: failed.source,
                kept_previous,
            });
            return;
        }
    };
    // A new version's grants wait for it to be swapped in: the old one
    // runs with its own until then.
    let reloading = reload::source(world, &name).is_some();
    let mut core = world.resource_mut::<Core>();
    if reloading {
        core.reloading.insert(name.clone(), plugin.clone());
    } else {
        core.running.insert(name.clone(), plugin.clone());
    }
    let mut loaded = world.resource_mut::<LoadedPlugins>();
    match loaded.0.iter_mut().find(|p| p.name() == name) {
        Some(old) => *old = plugin,
        None => loaded.0.push(plugin),
    }
    let ports = world.resource::<Core>().editor.ports();
    let call_wait = world.resource::<PluginBuild>().call_wait;
    // A new version replaces the module of the source loaded: the mods'
    // plugin reloads it (`EditorHost::unloaded` first), with the machine's
    // grants of this version.
    if let Some(handle) = reload::source(world, &name)
        && world
            .resource::<Assets<OxeonSource>>()
            .get(&handle)
            .is_some()
    {
        oxeon::set_mod_os(
            world,
            handle.id(),
            os_grants(&name, access, dir, ports, call_wait),
        );
        if let Some(mut source) = world.resource_mut::<Assets<OxeonSource>>().get_mut(&handle) {
            source.module = Some(module);
            source.shared = shared;
        }
        return;
    }
    let handle = world
        .resource_mut::<Assets<OxeonSource>>()
        .add(OxeonSource {
            source: String::new(),
            module: Some(module),
            name: Some(name.clone()),
            shared,
        });
    oxeon::set_mod_os(
        world,
        handle.id(),
        os_grants(&name, access, dir, ports, call_wait),
    );
    world.spawn(OxeonMod(handle.clone()));
    reload::loaded(world, &name, handle);
}

/// What the plugin `name` in `dir` reaching `access` of the machine is
/// given, as a program's grants: its folders, addresses and programs, and
/// nothing else (no arguments but its name, no environment, input, clock,
/// terminal, threads or host extensions), bounded so it never holds the
/// editor ([`MACHINE_WAIT`], children in its folder, never the editor's
/// ports nor its sessions', `ports`). `None` for a plugin reaching
/// nothing: it loads as every mod does.
fn os_grants(
    name: &str,
    access: &Access,
    dir: &Path,
    ports: Arc<oxeon_editor::Ports>,
    call_wait: Duration,
) -> Option<oxeon_runtime::OsGrants> {
    if access.is_empty() {
        return None;
    }
    for warning in oxeon_editor::machine::warnings(&oxeon_editor::Machine {
        listen: access.listen.clone(),
        ..Default::default()
    }) {
        bevy_log::warn!("plugin `{name}`: {warning}");
    }
    Some(oxeon_runtime::OsGrants {
        plugin: Some(oxeon_runtime::PluginBounds {
            wait: MACHINE_WAIT,
            call_wait,
            dir: std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf()),
            reserved_ports: oxeon_editor::machine::reserved_ports(),
            ports: Some(oxeon_runtime::SharedPorts(Arc::new(ListenerPorts(ports)))),
        }),
        args: vec![name.to_owned()],
        dirs: access
            .dirs
            .iter()
            .map(|d| oxeon_runtime::DirGrant {
                host: d.host.clone(),
                guest: d.guest.clone(),
                write: d.write,
            })
            .collect(),
        connect: access.connect.clone(),
        listen: access.listen.clone(),
        process: access
            .process
            .iter()
            .map(|p| oxeon_runtime::ProcessGrant {
                name: p.clone(),
                path: None,
            })
            .collect(),
        ..Default::default()
    })
}

/// The editor's ports as plugins' listeners take them
/// (`oxeon_runtime::PluginBounds::ports`): never a session's.
struct ListenerPorts(Arc<oxeon_editor::Ports>);

impl oxeon_runtime::PluginPorts for ListenerPorts {
    fn take(&self, port: u16) -> bool {
        self.0.hold_listener(port)
    }

    fn give_back(&self, port: u16) {
        self.0.release_listener(port);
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

/// Why a plugin wasn't built.
#[derive(Debug)]
pub enum BuildFailed {
    /// It changed since it was checked: reported as [`PluginRefused`].
    Refused(ApiError),
    /// It didn't compile, or the compiler failed on it: reported as
    /// [`ModReport::CompileFailed`].
    Compile(CompileFailed),
}

/// Why a plugin's package didn't compile: as [`ModReport::CompileFailed`]
/// gives it.
#[derive(Debug)]
pub struct CompileFailed {
    pub errors: Vec<String>,
    pub diagnostics: Vec<oxeon::diagnostics::Diagnostic>,
    pub source: String,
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

/// The names the types of the plugin's dependencies are shared under
/// (`common@0.1#9f3c..`), from its project (the plugin is its first
/// package), for the mods' plugin to let its module use.
fn shared_names(project: &oxeon_package::Project) -> Vec<String> {
    let mut names: Vec<String> = project
        .crates(0, oxeon_package::Target::Lib)
        .map(|crates| crates.into_iter().filter_map(|c| c.shared).collect())
        .unwrap_or_default();
    names.sort();
    names.dedup();
    names
}

/// The plugin `package` (as [`Editor::plugin_package`] checked it) built
/// into one module with its dependencies, as `oxeon build` builds a mod
/// package, against the editor's bindings `prelude`, with its metadata
/// (which `OxeonPlugin` loads a module compiled ahead of time with).
///
/// It's built from the project the core checked, whose `Oxeon.toml` was
/// read once: grants or dependencies changed since can't reach the build.
/// Its sources are read only inside its packages' folders (links followed).
/// A plugin whose `Oxeon.toml` changed meanwhile is refused all the same
/// (`plugin_changed`), so what runs is what's on disk. A compiler panic is
/// the plugin's failure, not the editor's, and so is a compile that isn't
/// done within `how.deadline` (`build_timed_out`, refused; the compile is
/// left to end on its own thread).
pub fn build(
    package: &PluginPackage,
    prelude: &str,
    how: &PluginBuild,
) -> Result<Vec<u8>, BuildFailed> {
    let project = &package.project;
    // The plugin is the project's first package (its own).
    let index = 0;
    let crates = project
        .crates(index, oxeon_package::Target::Lib)
        .map_err(|e| BuildFailed::Compile(CompileFailed::new(e.to_string())))?
        .into_iter()
        .map(|s| oxeon_compiler::sources::Crate {
            name: s.name,
            root: s.root,
            dir: s.dir,
            deps: s.deps,
            text: s.text,
            modules: s.modules,
            shared: s.shared,
        })
        .collect::<Vec<_>>();
    // The `editor` library, a crate of its own the plugin may use.
    let mut crates = crates;
    oxeon_compiler::sources::add_editor_library(&mut crates);
    let files = Confined(
        project
            .packages
            .iter()
            .filter_map(|p| std::fs::canonicalize(&p.dir).ok())
            .collect(),
    );
    // A mod, which names of the operating system only what the machine's
    // grants approved give it.
    let access = &package.access;
    let options = oxeon_compiler::Options {
        target: oxeon_compiler::Target::Mod,
        reach: oxeon_compiler::Reach {
            fs: !access.dirs.is_empty(),
            net: !access.connect.is_empty() || !access.listen.is_empty(),
            process: !access.process.is_empty(),
        },
        root: Some(project.root.clone()),
        experimental: project.experimental(index),
        overflow_wraps: !project.packages[index]
            .manifest
            .profile
            .overflow_checks
            .unwrap_or(true),
        ..Default::default()
    };
    let name = package.plugin.name();
    let slow_down = how
        .slow_down
        .iter()
        .find(|(slow, _)| slow == name)
        .map(|(_, by)| *by);
    let bindings = prelude.to_owned();
    let compiled = on_compiler_thread(how.deadline, move || {
        if let Some(by) = slow_down {
            std::thread::sleep(by);
        }
        let program = oxeon_compiler::sources::load(&crates, &files);
        let compiled = oxeon_compiler::compile_program_with(&program, &bindings, &options);
        (program, compiled)
    })
    .map_err(|stopped| match stopped {
        Stopped::Panicked(panic) => BuildFailed::Compile(CompileFailed::new(format!(
            "plugin `{name}`: the compiler failed on it (an internal compiler error, a bug in Oxeon): {panic}"
        ))),
        Stopped::TimedOut => BuildFailed::Refused(ApiError::new(
            "build_timed_out",
            format!(
                "plugin `{name}` wasn't built within {} s, so the editor started without it (a longer deadline: `oxeon-editor --build-deadline <seconds>`)",
                how.deadline.as_secs_f64()
            ),
        )),
    })?;
    let compiled = match compiled {
        (_, Ok(compiled)) => compiled,
        (program, Err(errors)) => {
            return Err(BuildFailed::Compile(CompileFailed {
                errors: errors
                    .iter()
                    .map(|e| {
                        let (file, located) = program.map.locate(e);
                        located.render_plain(&file.path.display().to_string(), &file.text)
                    })
                    .collect(),
                diagnostics: errors,
                source: program.text.clone(),
            }));
        }
    };
    // Hearing a core event needs the grant its read needs.
    events::check_observers(&package.plugin, &compiled).map_err(BuildFailed::Refused)?;
    let path = package.dir.join(oxeon_package::MANIFEST);
    if std::fs::read_to_string(&path).ok().as_deref() != Some(package.manifest.as_str()) {
        return Err(BuildFailed::Refused(ApiError::new(
            "plugin_changed",
            format!(
                "plugin `{name}`: `{}` changed while the plugin was loading: restart the editor to load it as it is now",
                path.display()
            ),
        )));
    }
    Ok(oxeon_compiler::metadata::embed(&compiled, prelude))
}

/// Source files read from disk, only inside the folders given (canonical),
/// links followed: a plugin's module can't be a link to the user's files.
struct Confined(Vec<std::path::PathBuf>);

impl Confined {
    fn inside(&self, path: &Path) -> Option<std::path::PathBuf> {
        let real = std::fs::canonicalize(path).ok()?;
        self.0
            .iter()
            .any(|dir| real.starts_with(dir))
            .then_some(real)
    }
}

impl oxeon_compiler::sources::Files for Confined {
    fn read(&self, path: &Path) -> Option<String> {
        std::fs::read_to_string(self.inside(path)?).ok()
    }
    fn read_bytes(&self, path: &Path) -> Option<Vec<u8>> {
        std::fs::read(self.inside(path)?).ok()
    }
    fn real_path(&self, path: &Path) -> Option<std::path::PathBuf> {
        std::fs::canonicalize(path).ok()
    }
}

/// The compiler's stack, as `OxeonPlugin` gives it.
const COMPILER_STACK: usize = 64 << 20;

/// Why [`on_compiler_thread`] has no value.
#[derive(Debug, PartialEq)]
enum Stopped {
    /// `f` panicked, with this message.
    Panicked(String),
    /// `f` wasn't done within the deadline.
    TimedOut,
}

/// Runs `f` (a compile) on a thread of its own with [`COMPILER_STACK`],
/// waiting at most `deadline` for it: its value, the message it panicked
/// with, or [`Stopped::TimedOut`]. A thread can't be stopped from outside,
/// so one past the deadline is left to end on its own, its value dropped
/// (it owns all it uses, hence `'static`).
fn on_compiler_thread<T: Send + 'static>(
    deadline: Duration,
    f: impl FnOnce() -> T + Send + 'static,
) -> Result<T, Stopped> {
    let (send, receive) = std::sync::mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("oxeon-compile".to_owned())
        .stack_size(COMPILER_STACK)
        .spawn(move || {
            let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));
            // Nobody waits past the deadline: then the value is dropped.
            let _ = send.send(done.map_err(|panic| {
                panic
                    .downcast_ref::<&str>()
                    .map(|s| (*s).to_owned())
                    .or_else(|| panic.downcast_ref::<String>().cloned())
                    .unwrap_or_else(|| "it panicked".to_owned())
            }));
        })
        .map_err(|e| Stopped::Panicked(format!("no thread for the compiler: {e}")))?;
    match receive.recv_timeout(deadline) {
        Ok(done) => done.map_err(Stopped::Panicked),
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => Err(Stopped::TimedOut),
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
            Err(Stopped::Panicked("it panicked".to_owned()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LONG: Duration = Duration::from_secs(600);

    /// A compiler panic (an internal compiler error) is returned, not
    /// passed on: the plugin fails, the editor doesn't.
    #[test]
    fn a_compiler_panic_is_the_plugins_failure() {
        assert_eq!(on_compiler_thread(LONG, || 7), Ok(7));
        let failed = on_compiler_thread(LONG, || -> u32 { panic!("ICE: no layout for `T`") });
        assert_eq!(
            failed,
            Err(Stopped::Panicked("ICE: no layout for `T`".to_owned()))
        );
        let failed = on_compiler_thread(LONG, || -> u32 { panic!("{} broke", "codegen") });
        assert_eq!(failed, Err(Stopped::Panicked("codegen broke".to_owned())));
    }

    /// A compile that never ends is given up at the deadline, and the
    /// caller goes on while it runs.
    #[test]
    fn a_compile_past_the_deadline_is_left_running() {
        let start = std::time::Instant::now();
        let stopped = on_compiler_thread(Duration::from_millis(50), || {
            loop {
                std::thread::sleep(Duration::from_millis(10));
            }
        });
        assert_eq!(stopped, Err::<(), _>(Stopped::TimedOut));
        assert!(start.elapsed() < Duration::from_secs(5));
    }
}
