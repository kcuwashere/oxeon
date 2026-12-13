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
//! installing again changes. Each round the app reads `Plugins.lock`
//! again: a plugin installed again from another folder is watched there
//! (and reloaded from it), one installed from git or removed no longer is.
//! One uninstalled with `:uninstall` is forgotten at once ([`forget`]).
//!
//! The files are looked at on a thread of their own, one round at a time,
//! so a big folder never holds up the editor's frames; a round stops at
//! [`MAX_WATCHED_ENTRIES`] entries and [`MAX_WATCHED_DEPTH`] folders deep.
//! At most [`MAX_BUILDS`] plugins build at once; the others changed wait
//! their turn, in the order their changes were seen.

use std::collections::{HashMap, VecDeque};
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

/// The most entries (files and folders, of any name) a round looks at in
/// one plugin's folder: past them, the rest is left out of the comparison.
/// (The core's limit for a plugin's digest, which refuses a bigger folder.)
pub const MAX_WATCHED_ENTRIES: usize = oxeon_editor::MAX_PLUGIN_ENTRIES;

/// How many folders deep in a plugin's folder a round looks (as deep as
/// its digest's files are read).
pub const MAX_WATCHED_DEPTH: usize = oxeon_editor::MAX_PLUGIN_DEPTH;

/// The most plugins built at once, on reloading.
pub const MAX_BUILDS: usize = 2;

/// The plugins watched, by name.
#[derive(Resource, Default)]
pub(crate) struct Watched {
    plugins: HashMap<String, Watch>,
    /// When the files are next looked at.
    next: Option<Instant>,
    /// The round looking at the files, under way: each plugin's name,
    /// folder, and files.
    stamping: Option<Mutex<Receiver<Round>>>,
    /// The plugins changed, waiting for a build, oldest change first.
    queued: VecDeque<String>,
    /// Builds of plugins no longer watched (uninstalled), under way: what
    /// they give is dropped, but they count towards [`MAX_BUILDS`] until
    /// they end.
    dropped: Vec<Mutex<Receiver<Built>>>,
}

struct Watch {
    /// The plugin's folder (its path dependencies are inside it); `None`:
    /// it's installed from git now, so not watched.
    dir: Option<PathBuf>,
    /// Its files as last seen.
    stamp: Stamp,
    /// Its module's source, once it's loaded.
    source: Option<Handle<OxeonSource>>,
    /// A build under way: the package checked and what the build gave.
    building: Option<Mutex<Receiver<Built>>>,
}

type Built = (PluginPackage, Result<Vec<u8>, BuildFailed>);

/// A round's stamps: each plugin's name, folder, and files.
type Round = Vec<(String, PathBuf, Stamp)>;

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
        dir: Some(dir),
        source: None,
        building: None,
    };
    world
        .resource_mut::<Watched>()
        .plugins
        .insert(name.to_owned(), watch);
}

/// Stops watching the plugin `name` (uninstalled): a build under way is
/// dropped as it finishes (counted towards [`MAX_BUILDS`] until then), and
/// a change queued isn't built.
pub(crate) fn forget(world: &mut World, name: &str) {
    let mut watched = world.resource_mut::<Watched>();
    if let Some(building) = watched.plugins.remove(name).and_then(|w| w.building) {
        watched.dropped.push(building);
    }
    watched.queued.retain(|n| n != name);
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

/// Takes the builds that finished and the round of looking at the files
/// that did, queues the plugins whose files changed, starts builds for
/// those queued (at most [`MAX_BUILDS`] at once, one at a time per plugin:
/// a change during a build is seen after it), and every [`WATCH_EVERY`]
/// starts a round.
fn look(world: &mut World) {
    let mut finished = Vec::new();
    let mut watched = world.resource_mut::<Watched>();
    watched.dropped.retain(|building| {
        matches!(
            building
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .try_recv(),
            Err(TryRecvError::Empty)
        )
    });
    for (name, watch) in &mut watched.plugins {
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
        // Uninstalled this frame: taken out of the world at its end.
        if !world.resource::<Core>().editor.uninstalling(&name) {
            built_plugin(
                world,
                name,
                package.plugin,
                &package.access,
                &package.dir,
                built,
            );
        }
    }

    take_round(world.resource_mut::<Watched>().into_inner());
    start_builds(world);

    let now = Instant::now();
    if world.resource::<Watched>().stamping.is_some()
        || world
            .resource::<Watched>()
            .next
            .is_some_and(|next| now < next)
    {
        return;
    }
    world.resource_mut::<Watched>().next = Some(now + WATCH_EVERY);
    follow_lock(world);
    let mut watched = world.resource_mut::<Watched>();
    let dirs: Vec<(String, PathBuf)> = watched
        .plugins
        .iter()
        .filter_map(|(name, w)| Some((name.clone(), w.dir.clone()?)))
        .collect();
    if dirs.is_empty() {
        return;
    }
    let (send, receive) = std::sync::mpsc::sync_channel(1);
    let started = std::thread::Builder::new()
        .name("oxeon-plugin-watch".to_owned())
        .spawn(move || {
            let stamps = dirs
                .into_iter()
                .map(|(name, dir)| {
                    let stamp = stamp(&dir);
                    (name, dir, stamp)
                })
                .collect();
            let _ = send.send(stamps);
        });
    match started {
        Ok(_) => watched.stamping = Some(Mutex::new(receive)),
        Err(e) => bevy_log::error!("plugins' files aren't looked at: no thread to do it: {e}"),
    }
}

/// Takes the round of looking at the files, if it's finished: a plugin
/// whose files changed (and still in the folder looked at) is queued.
fn take_round(watched: &mut Watched) {
    let Some(stamping) = &watched.stamping else {
        return;
    };
    let received = stamping
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .try_recv();
    let stamps = match received {
        Ok(stamps) => stamps,
        Err(TryRecvError::Empty) => return,
        Err(TryRecvError::Disconnected) => {
            bevy_log::error!("plugins' files: a round looking at them stopped without a result");
            Vec::new()
        }
    };
    watched.stamping = None;
    for (name, dir, stamp) in stamps {
        let Some(watch) = watched.plugins.get_mut(&name) else {
            continue;
        };
        if watch.dir.as_ref() != Some(&dir) || stamp == watch.stamp {
            continue;
        }
        watch.stamp = stamp;
        if !watched.queued.contains(&name) {
            watched.queued.push_back(name);
        }
    }
}

/// Follows `Plugins.lock`: a watched plugin installed again from another
/// folder is watched there, and reloaded from it on the next round; one
/// installed from git, or removed, isn't watched any more.
fn follow_lock(world: &mut World) {
    let Ok(installed) = world.resource::<Core>().editor.installed() else {
        return;
    };
    let mut watched = world.resource_mut::<Watched>();
    for (name, watch) in &mut watched.plugins {
        let dir = installed
            .iter()
            .find(|entry| entry.name == *name)
            .and_then(|entry| entry.source.strip_prefix("path+"))
            .map(PathBuf::from);
        if dir != watch.dir {
            watch.dir = dir;
            // (Seen as changed: a folder's files never stamp empty, as it
            // has its `Oxeon.toml`.)
            watch.stamp = Stamp::new();
        }
    }
}

/// Starts builds for the plugins queued, oldest first, while fewer than
/// [`MAX_BUILDS`] are under way. A plugin building already stays queued.
fn start_builds(world: &mut World) {
    let prelude = world.resource::<OxeonBindings>().prelude.clone();
    let how = world.resource::<crate::PluginBuild>().clone();
    let mut waiting = VecDeque::new();
    loop {
        let mut watched = world.resource_mut::<Watched>();
        let building = watched
            .plugins
            .values()
            .filter(|w| w.building.is_some())
            .count()
            + watched.dropped.len();
        if building >= MAX_BUILDS {
            break;
        }
        let Some(name) = watched.queued.pop_front() else {
            break;
        };
        if world.resource::<Core>().editor.uninstalling(&name) {
            // Uninstalled, not forgotten yet (it is at the frame's end).
            continue;
        }
        let watched = world.resource::<Watched>();
        match watched.plugins.get(&name) {
            // Installed from git or removed since.
            None => continue,
            Some(w) if w.dir.is_none() => continue,
            Some(w) if w.building.is_some() => {
                waiting.push_back(name);
                continue;
            }
            Some(_) => {}
        }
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
        let how = how.clone();
        let started = std::thread::Builder::new()
            .name("oxeon-plugin-reload".to_owned())
            .spawn(move || {
                let built = build(&package, &prelude, &how);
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
    let mut watched = world.resource_mut::<Watched>();
    for name in waiting.into_iter().rev() {
        watched.queued.push_front(name);
    }
}

/// What the plugin in `dir` is built from, as it is now: its `.ox` files,
/// `Oxeon.toml`s and `Oxeon.lock`s, outside hidden folders and `target`
/// (links to files followed, links to folders not), within
/// [`MAX_WATCHED_ENTRIES`] entries and [`MAX_WATCHED_DEPTH`] folders deep.
pub(crate) fn stamp(dir: &Path) -> Stamp {
    let mut files = Vec::new();
    let mut folders = vec![(dir.to_path_buf(), 0)];
    let mut entries_seen = 0;
    'walk: while let Some((folder, depth)) = folders.pop() {
        let Ok(entries) = std::fs::read_dir(&folder) else {
            continue;
        };
        for entry in entries.flatten() {
            if entries_seen == MAX_WATCHED_ENTRIES {
                break 'walk;
            }
            entries_seen += 1;
            let path = entry.path();
            let name = entry.file_name();
            let name = name.to_string_lossy();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                if depth < MAX_WATCHED_DEPTH && !name.starts_with('.') && name != "target" {
                    folders.push((path, depth + 1));
                }
                continue;
            }
            if !(name.ends_with(".ox") || name == "Oxeon.toml" || name == "Oxeon.lock") {
                continue;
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder past the cap is looked at only up to it, the walk stopping
    /// there (not only the files kept), and only so deep.
    #[test]
    fn a_round_stops_at_the_cap_and_the_depth() {
        let dir = std::env::temp_dir().join(format!("oxeon-reload-stamp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        // Past the cap with files it doesn't keep, in folders of their own,
        // each with one it keeps: not every folder is reached.
        let folders = MAX_WATCHED_ENTRIES / 64 + 8;
        for i in 0..folders {
            let sub = dir.join(format!("junk{i}"));
            std::fs::create_dir_all(&sub).unwrap();
            std::fs::write(sub.join("kept.ox"), "").unwrap();
            for j in 0..64 {
                std::fs::write(sub.join(format!("{j}.txt")), "").unwrap();
            }
        }
        let files = stamp(&dir);
        assert!(files.len() < folders, "{} of {folders}", files.len());

        let _ = std::fs::remove_dir_all(&dir);
        let mut deep = dir.clone();
        for i in 0..=MAX_WATCHED_DEPTH + 2 {
            std::fs::create_dir_all(&deep).unwrap();
            std::fs::write(deep.join(format!("at{i}.ox")), "").unwrap();
            deep = deep.join("d");
        }
        let kept: Vec<String> = stamp(&dir)
            .into_iter()
            .map(|(p, ..)| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(kept.len(), MAX_WATCHED_DEPTH + 1, "{kept:?}");
        assert!(kept.contains(&format!("at{MAX_WATCHED_DEPTH}.ox")));

        let _ = std::fs::remove_dir_all(&dir);
        for i in 0..MAX_WATCHED_ENTRIES + 100 {
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join(format!("{i}.ox")), "").unwrap();
        }
        assert_eq!(stamp(&dir).len(), MAX_WATCHED_ENTRIES);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
