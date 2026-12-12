//! Reloading plugins as their files change (docs/EDITOR.md, "Running in
//! the editor"). Each plugin installed from a folder is watched: every
//! [`WATCH_EVERY`] the app compares its files' sizes and times with what
//! it saw last; on a change it checks the plugin again as at start
//! (`Editor::plugin_package`: grants that grew are refused, as the
//! installer refuses them), builds it on a thread of its own, so the
//! editor's frames go on, and gives the new module to the mods' plugin,
//! which swaps it in. Its old version's panels and commands go right
//! before the new one runs (`EditorHost::unloaded`, `Core`). A version
//! refused or not compiling leaves the old one running, as a mod's does.
//!
//! A git plugin isn't watched: it loads from its locked commit, which only
//! installing again changes.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant, SystemTime};

use bevy_app::{App, Update};
use bevy_asset::Handle;
use bevy_ecs::prelude::*;
use oxeon::{OxeonBindings, OxeonSource};
use oxeon_editor::PluginPackage;

use crate::{BuildFailed, Core, build, built_plugin, refuse};

/// How often the app looks at the plugins' files.
pub const WATCH_EVERY: Duration = Duration::from_millis(500);

/// The most files of a plugin's folder the app watches (sources and
/// manifests): past them, the rest is left out of the comparison.
const MAX_WATCHED_FILES: usize = 4096;

/// The plugins watched, by name.
#[derive(Resource, Default)]
pub(crate) struct Watched {
    plugins: HashMap<String, Watch>,
    /// When the files are next looked at.
    next: Option<Instant>,
}

struct Watch {
    /// The plugin's folder (its path dependencies are inside it).
    dir: PathBuf,
    /// Its files as last seen.
    stamp: Stamp,
    /// Its module's source, once it's loaded.
    source: Option<Handle<OxeonSource>>,
    /// A build under way: the package checked and what the build gave.
    building: Option<Mutex<Receiver<Built>>>,
}

type Built = (PluginPackage, Result<Vec<u8>, BuildFailed>);

/// Each watched file's path, size and modification time, sorted.
type Stamp = Vec<(PathBuf, u64, Option<SystemTime>)>;

pub(crate) fn add(app: &mut App) {
    app.init_resource::<Watched>().add_systems(Update, look);
}

/// Watches the plugin `name` if `source` (its lockfile entry's) is a
/// folder, its files as they are now.
pub(crate) fn watch(world: &mut World, name: &str, source: &str) {
    let Some(dir) = source.strip_prefix("path+") else {
        return;
    };
    let dir = PathBuf::from(dir);
    let watch = Watch {
        stamp: stamp(&dir),
        dir,
        source: None,
        building: None,
    };
    world
        .resource_mut::<Watched>()
        .plugins
        .insert(name.to_owned(), watch);
}

/// The source of the plugin `name`'s module, if it's loaded.
pub(crate) fn source(world: &World, name: &str) -> Option<Handle<OxeonSource>> {
    world
        .get_resource::<Watched>()?
        .plugins
        .get(name)?
        .source
        .clone()
}

/// The plugin `name` is loaded from `handle`'s module.
pub(crate) fn loaded(world: &mut World, name: &str, handle: Handle<OxeonSource>) {
    if let Some(watch) = world.resource_mut::<Watched>().plugins.get_mut(name) {
        watch.source = Some(handle);
    }
}

/// Takes the builds that finished, then, every [`WATCH_EVERY`], starts one
/// for each plugin whose files changed (one at a time per plugin: a change
/// during a build is seen after it).
fn look(world: &mut World) {
    let mut finished = Vec::new();
    for (name, watch) in &mut world.resource_mut::<Watched>().plugins {
        let Some(building) = &watch.building else {
            continue;
        };
        let received = building
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .try_recv();
        match received {
            Ok(built) => finished.push((name.clone(), built)),
            Err(TryRecvError::Empty) => continue,
            // (`build` catches the compiler's panics; this is the rest.)
            Err(TryRecvError::Disconnected) => {
                bevy_log::error!("plugin `{name}`: its build stopped without a result");
            }
        }
        watch.building = None;
    }
    for (name, (package, built)) in finished {
        built_plugin(world, name, package.plugin, built);
    }

    let now = Instant::now();
    let mut watched = world.resource_mut::<Watched>();
    if watched.next.is_some_and(|next| now < next) {
        return;
    }
    watched.next = Some(now + WATCH_EVERY);
    let mut changed = Vec::new();
    for (name, watch) in &mut watched.plugins {
        if watch.building.is_some() {
            continue;
        }
        let stamp = stamp(&watch.dir);
        if stamp != watch.stamp {
            watch.stamp = stamp;
            changed.push(name.clone());
        }
    }
    let prelude = world.resource::<OxeonBindings>().prelude.clone();
    for name in changed {
        bevy_log::info!("plugin `{name}` changed: reloading it");
        let checked = world.resource::<Core>().editor.plugin_package(&name);
        let package = match checked {
            Ok(package) => package,
            Err(error) => {
                refuse(world, Some(name), error);
                continue;
            }
        };
        let (send, receive) = std::sync::mpsc::sync_channel(1);
        let prelude = prelude.clone();
        let started = std::thread::Builder::new()
            .name("oxeon-plugin-reload".to_owned())
            .spawn(move || {
                let built = build(&package, &prelude);
                let _ = send.send((package, built));
            });
        match started {
            Ok(_) => {
                if let Some(watch) = world.resource_mut::<Watched>().plugins.get_mut(&name) {
                    watch.building = Some(Mutex::new(receive));
                }
            }
            Err(e) => {
                bevy_log::error!("plugin `{name}` isn't reloaded: no thread to build it: {e}")
            }
        }
    }
}

/// What the plugin in `dir` is built from, as it is now: its `.ox` files,
/// `Oxeon.toml`s and `Oxeon.lock`s, outside hidden folders and `target`
/// (links to files followed, links to folders not).
fn stamp(dir: &Path) -> Stamp {
    let mut files = Vec::new();
    let mut folders = vec![dir.to_path_buf()];
    while let Some(folder) = folders.pop() {
        let Ok(entries) = std::fs::read_dir(&folder) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name();
            let name = name.to_string_lossy();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                if !name.starts_with('.') && name != "target" {
                    folders.push(path);
                }
                continue;
            }
            if !(name.ends_with(".ox") || name == "Oxeon.toml" || name == "Oxeon.lock") {
                continue;
            }
            if files.len() == MAX_WATCHED_FILES {
                break;
            }
            let meta = std::fs::metadata(&path).ok();
            files.push((
                path,
                meta.as_ref().map_or(0, |m| m.len()),
                meta.and_then(|m| m.modified().ok()),
            ));
        }
    }
    files.sort();
    files
}
