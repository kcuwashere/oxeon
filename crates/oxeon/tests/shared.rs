//! Mods sharing a dependency's types: two mods built with the same package
//! (`common`) use one resource and one component of each of its types, as
//! two Rust plugins using one crate do; their own types stay their own.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use bevy::ecs::message::Messages;
use bevy::prelude::*;
use bevy_asset::{AssetPlugin, AssetServer, LoadState};
use oxeon::prelude::*;
use oxeon_compiler::sources::{Crate, Disk, load as load_crates};

/// Lets the mods' systems run, once every mod has loaded.
#[derive(Resource, Reflect, Default)]
#[reflect(Resource)]
struct Go(bool);

/// A host-made node a mod may own (`OwnedByMod`).
#[derive(Component, Reflect, Default)]
#[reflect(Component)]
struct Panel;

#[path = "mods/shared/common.ox"]
mod common;

#[path = "mods/shared/a.ox"]
mod a;

#[path = "mods/shared/b.ox"]
mod b;

/// Another version of `common` (`common@0.2` for the mods): in rustc's
/// build, a crate of its own.
#[allow(clippy::duplicate_mod)] // (The same file on purpose: two versions.)
#[path = "mods/shared/common.ox"]
mod common_v2;

#[path = "mods/shared/c.ox"]
mod c;

/// What the mods compiled by rustc say, in order.
static SAID: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

fn say(s: String) {
    SAID.lock().unwrap_or_else(|e| e.into_inner()).push(s);
}

/// The game, with `plugins` (the mods compiled by rustc) added.
fn game(assets: &Path, plugins: impl FnOnce(&mut App)) -> App {
    game_with(assets, OxeonPlugin::default(), plugins)
}

fn game_with(assets: &Path, oxeon: OxeonPlugin, plugins: impl FnOnce(&mut App)) -> App {
    let mut app = App::new();
    app.add_plugins((
        TaskPoolPlugin::default(),
        AssetPlugin {
            file_path: assets.to_string_lossy().into_owned(),
            ..Default::default()
        },
        oxeon,
    ))
    .register_type::<Go>()
    .register_type::<Panel>()
    .init_resource::<Go>()
    .expose_to_mods::<Go>()
    .expose_to_mods::<Panel>()
    .expose_bevy_to_mods();
    plugins(&mut app);
    app.finish();
    app.cleanup();
    app
}

/// A scratch folder for one test's packages and modules.
fn scratch(test: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("oxeon-shared-{test}-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A mod's source as a mod writes it: `common` is its dependency, and the
/// game's types come with Bevy's.
fn as_mod(source: &str) -> String {
    source
        .replace("crate::common::", "common::")
        .replace("crate::common_v2::", "common::")
        .replace(
            "use crate::{Go, say};",
            "fn say(s: String) {\n    info!(\"{s}\");\n}",
        )
}

/// Builds the mod `name` (its `src/lib.ox`) with its own copy of `common`
/// (`common`'s text, shared as `shared`), as `oxeon build` does in a mod
/// package depending on it: `{name}.wasm` in `dir`.
fn build(app: &App, dir: &Path, name: &str, source: &str, common: &str, shared: &str) {
    let write = |path: PathBuf, text: &str| {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    let root = dir.join(name).join("src/lib.ox");
    let dep = dir.join(format!("{name}-common")).join("src/lib.ox");
    write(root.clone(), source);
    write(dep.clone(), common);
    let mut krate = Crate::new(name, root);
    krate.deps = vec![("common".to_owned(), 1)];
    let dep = Crate {
        shared: Some(shared.to_owned()),
        ..Crate::new("common", dep)
    };
    let prelude = app
        .world()
        .resource::<oxeon::OxeonBindings>()
        .prelude
        .clone();
    let program = load_crates(&[krate, dep], &Disk);
    let options = oxeon_compiler::Options {
        target: oxeon_compiler::Target::Mod,
        ..Default::default()
    };
    let compiled = oxeon_compiler::compile_program_with(&program, &prelude, &options)
        .unwrap_or_else(|e| panic!("{e:?}"));
    let notes: Vec<&str> = compiled
        .warnings
        .iter()
        .map(|w| w.message.as_str())
        .collect();
    assert!(notes.is_empty(), "{name}: {notes:?}");
    std::fs::write(
        dir.join(format!("{name}.wasm")),
        oxeon_compiler::metadata::embed(&compiled, &prelude),
    )
    .unwrap();
}

/// Loads `{name}.wasm`; the reports until it loaded or failed.
fn load(app: &mut App, name: &str) -> Vec<ModReport> {
    let handle = app
        .world()
        .resource::<AssetServer>()
        .load::<OxeonSource>(format!("{name}.wasm"));
    app.world_mut().spawn(OxeonMod(handle.clone()));
    wait(app, name, &handle)
}

/// The entity holding `{name}.wasm`'s [`OxeonMod`].
fn mod_entity(app: &mut App, name: &str) -> (Entity, Handle<OxeonSource>) {
    let file = format!("{name}.wasm");
    let mut q = app.world_mut().query::<(Entity, &OxeonMod)>();
    let world = app.world();
    let server = world.resource::<AssetServer>();
    q.iter(world)
        .find(|(_, m)| {
            server
                .get_path(m.0.id())
                .is_some_and(|p| p.path().ends_with(&file))
        })
        .map(|(e, m)| (e, m.0.clone()))
        .unwrap_or_else(|| panic!("{file} isn't loaded"))
}

/// Loads `{name}.wasm` again (as a hot reload does); the reports until it
/// loaded or failed.
fn reload(app: &mut App, name: &str) -> Vec<ModReport> {
    let (_, handle) = mod_entity(app, name);
    app.world()
        .resource::<AssetServer>()
        .reload(format!("{name}.wasm"));
    wait(app, name, &handle)
}

/// Unloads `{name}.wasm`: no entity holds it any more.
fn unload(app: &mut App, name: &str) {
    let (entity, _) = mod_entity(app, name);
    app.world_mut().despawn(entity);
    // (Bevy sees the handle dropped, then the mod is removed.)
    for _ in 0..3 {
        app.update();
    }
}

fn wait(app: &mut App, name: &str, handle: &Handle<OxeonSource>) -> Vec<ModReport> {
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut seen = Vec::new();
    loop {
        app.update();
        seen.extend(
            app.world_mut()
                .resource_mut::<Messages<ModReport>>()
                .drain(),
        );
        let done = seen.iter().any(|r| {
            matches!(
                r,
                ModReport::Loaded { .. } | ModReport::CompileFailed { .. }
            )
        });
        if done {
            return seen;
        }
        if let LoadState::Failed(err) = app.world().resource::<AssetServer>().load_state(handle) {
            panic!("{name} failed to load: {err}");
        }
        assert!(Instant::now() < deadline, "timed out loading {name}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn loaded(reports: &[ModReport]) -> bool {
    reports
        .iter()
        .any(|r| matches!(r, ModReport::Loaded { notes, .. } if notes.is_empty()))
}

fn logs(app: &mut App) -> Vec<String> {
    app.world_mut()
        .resource_mut::<Messages<ModLog>>()
        .drain()
        .map(|l| l.text)
        .collect()
}

/// Runs native games one at a time: their mods say what they say into
/// one list.
static NATIVE: std::sync::Mutex<()> = std::sync::Mutex::new(());

const COMMON: &str = include_str!("mods/shared/common.ox");
const A: &str = include_str!("mods/shared/a.ox");
const B: &str = include_str!("mods/shared/b.ox");
const C: &str = include_str!("mods/shared/c.ox");

/// Builds and loads each of `mods` (name, source as rustc builds it, and
/// the name its `common` is shared under), in order.
fn load_mods(app: &mut App, dir: &Path, mods: &[(&str, &str, &str)]) {
    for (name, source, shared) in mods {
        build(app, dir, name, &as_mod(source), COMMON, shared);
    }
    for (name, ..) in mods {
        let reports = load(app, name);
        assert!(loaded(&reports), "{reports:?}");
    }
    logs(app);
}

/// What the mods say in each of `n` frames, each frame's sorted (the
/// `report`s may run in either order).
fn frames(app: &mut App, native: bool, n: usize) -> Vec<String> {
    let mut said = Vec::new();
    for _ in 0..n {
        app.update();
        let mut frame = if native {
            std::mem::take(&mut *SAID.lock().unwrap_or_else(|e| e.into_inner()))
        } else {
            logs(app)
        };
        frame.sort();
        said.extend(frame);
    }
    said
}

/// Three frames of the game with `plugins` compiled by rustc, and of the
/// game with `mods` loaded as mods.
fn both(
    test: &str,
    plugins: impl FnOnce(&mut App),
    mods: &[(&str, &str, &str)],
) -> (Vec<String>, Vec<String>) {
    let native = {
        let _one = NATIVE.lock().unwrap_or_else(|e| e.into_inner());
        SAID.lock().unwrap_or_else(|e| e.into_inner()).clear();
        let dir = scratch(&format!("{test}-native"));
        let mut app = game(&dir, plugins);
        app.update();
        app.world_mut().resource_mut::<Go>().0 = true;
        let said = frames(&mut app, true, 3);
        std::fs::remove_dir_all(&dir).ok();
        said
    };
    let dir = scratch(&format!("{test}-mods"));
    let mut app = game(&dir, |_| {});
    load_mods(&mut app, &dir, mods);
    app.world_mut().resource_mut::<Go>().0 = true;
    let said = frames(&mut app, false, 3);
    std::fs::remove_dir_all(&dir).ok();
    (native, said)
}

/// `a.ox` and `b.ox` each add `common`'s `Points` and spawn its `Hp`: as
/// mods, as as plugins compiled by rustc, they see one `Points` (both add
/// to it) and each other's `Hp`s, while each one's `Ticks` is its own.
#[test]
fn mods_share_a_dependencys_resource_and_component_as_plugins_do() {
    let (native, mods) = both(
        "share",
        |app| {
            app.add_plugins((a::plugin, b::plugin));
        },
        &[("a", A, "common@0.1"), ("b", B, "common@0.1")],
    );
    assert_eq!(
        native,
        [
            "a: points 11 ticks 1 hp 9 in 2",
            "b: points 11 ticks 100 hp 9 in 2",
            "a: points 22 ticks 2 hp 3 in 2",
            "b: points 22 ticks 200 hp 3 in 2",
            "a: points 33 ticks 3 hp -3 in 2",
            "b: points 33 ticks 300 hp -3 in 2",
        ]
    );
    assert_eq!(mods, native);
}

/// A mod built with an incompatible version of `common` (`common@0.2`,
/// `c.ox`) has types of its own: its `Points` and `Hp` aren't `a.ox`'s, as
/// with two versions of one crate in a Rust app.
#[test]
fn another_version_of_a_dependency_has_types_of_its_own() {
    let (native, mods) = both(
        "versions",
        |app| {
            app.add_plugins((a::plugin, c::plugin));
        },
        &[("a", A, "common@0.1"), ("c", C, "common@0.2")],
    );
    assert_eq!(
        native,
        [
            "a: points 1 ticks 1 hp 9 in 1",
            "c: points 100 ticks 1000 hp 17 in 1",
            "a: points 2 ticks 2 hp 8 in 1",
            "c: points 200 ticks 2000 hp 14 in 1",
            "a: points 3 ticks 3 hp 7 in 1",
            "c: points 300 ticks 3000 hp 11 in 1",
        ]
    );
    assert_eq!(mods, native);
}

/// A shared component doesn't widen what a mod reaches: `spy` queries
/// `common::Hp` everywhere, and doesn't see (or change) the one `owner`
/// put under its own panel, while `owner` sees `spy`'s, which is no one's.
#[test]
fn a_shared_component_under_another_mods_node_stays_out_of_reach() {
    let dir = scratch("reach");
    let mut app = game(&dir, |_| {});
    app.world_mut()
        .spawn((Panel, oxeon::OwnedByMod("owner.wasm".to_owned())));
    let owner = "use common::Hp;\n\n\
        fn spawn(mut commands: Commands, panels: Query<Entity, With<Panel>>) {\n    for p in &panels {\n        commands.spawn((Hp(100), ChildOf(p)));\n    }\n}\n\n\
        fn report(go: Res<Go>, q: Query<&Hp>) {\n    if go.0 {\n        for h in &q {\n            info!(\"owner: {}\", h.0);\n        }\n    }\n}\n\n\
        pub fn plugin(app: &mut App) {\n    app.add_systems(Startup, spawn);\n    app.add_systems(PostUpdate, report);\n}\n";
    let spy = "use common::Hp;\n\n\
        fn spawn(mut commands: Commands) {\n    commands.spawn(Hp(1));\n}\n\n\
        fn zero(go: Res<Go>, mut q: Query<&mut Hp>) {\n    if go.0 {\n        for mut h in &mut q {\n            h.0 = 0;\n            info!(\"spy: zeroed one\");\n        }\n    }\n}\n\n\
        pub fn plugin(app: &mut App) {\n    app.add_systems(Startup, spawn);\n    app.add_systems(Update, zero);\n}\n";
    build(&app, &dir, "owner", owner, COMMON, "common@0.1");
    build(&app, &dir, "spy", spy, COMMON, "common@0.1");
    for name in ["owner", "spy"] {
        let reports = load(&mut app, name);
        assert!(loaded(&reports), "{reports:?}");
    }
    logs(&mut app);
    app.world_mut().resource_mut::<Go>().0 = true;
    app.update();
    let mut said = logs(&mut app);
    said.sort();
    assert_eq!(said, ["owner: 0", "owner: 100", "spy: zeroed one"]);
    std::fs::remove_dir_all(&dir).ok();
}

/// A mod whose `common` lays `Hp` out otherwise than the loaded mod's is
/// refused, naming the type and the mod using it, until that mod is gone;
/// one built with an incompatible version (`common@0.2`) has types of its
/// own, as two versions of a crate in one Rust app do.
#[test]
fn a_shared_type_laid_out_otherwise_is_refused() {
    let dir = scratch("layout");
    let mut app = game(&dir, |_| {});
    let other = COMMON.replace(
        "pub struct Hp(pub i32);",
        "pub struct Hp(pub i32, pub i32);",
    );
    let user = "use common::Hp;\n\n\
        fn spawn(mut commands: Commands) {\n    commands.spawn(Hp(1));\n}\n\n\
        pub fn plugin(app: &mut App) {\n    app.add_systems(Startup, spawn);\n}\n";
    let user2 = user.replace("Hp(1)", "Hp(1, 2)");
    build(&app, &dir, "first", user, COMMON, "common@0.1");
    build(&app, &dir, "second", &user2, &other, "common@0.1");
    build(&app, &dir, "third", &user2, &other, "common@0.2");
    assert!(loaded(&load(&mut app, "first")));
    let reports = load(&mut app, "second");
    let errors: Vec<&String> = reports
        .iter()
        .filter_map(|r| match r {
            ModReport::CompileFailed { errors, .. } => Some(errors),
            _ => None,
        })
        .flatten()
        .collect();
    assert_eq!(
        errors,
        [
            "`common::Hp` is laid out differently than in the mod `first.wasm`, which uses it too: mods share `common`'s types only when they're built with the same version of `common` (`common@0.1`)"
        ]
    );
    let reports = load(&mut app, "third");
    assert!(loaded(&reports), "{reports:?}");
    // Once no mod uses `first`'s `Hp`, `second`'s may.
    unload(&mut app, "first");
    let reports = reload(&mut app, "second");
    assert!(loaded(&reports), "{reports:?}");
    std::fs::remove_dir_all(&dir).ok();
}

/// Reloading or unloading one mod keeps the shared `Points` for the other,
/// as it is, whether or not reloads restart a mod: as a Rust app's
/// resource stays while a plugin uses it. Once no mod uses it, it's gone,
/// and the next mod adding it starts it again.
#[test]
fn reloading_or_unloading_one_mod_keeps_the_shared_resource_for_the_other() {
    for restart in [false, true] {
        let dir = scratch(&format!("reload-{restart}"));
        let oxeon = OxeonPlugin {
            restart_on_reload: restart,
            ..Default::default()
        };
        let mut app = game_with(&dir, oxeon, |_| {});
        let go = |app: &mut App, on: bool| app.world_mut().resource_mut::<Go>().0 = on;
        load_mods(
            &mut app,
            &dir,
            &[("a", A, "common@0.1"), ("b", B, "common@0.1")],
        );
        go(&mut app, true);
        let mut said = frames(&mut app, false, 1);
        go(&mut app, false);
        assert!(loaded(&reload(&mut app, "a")));
        logs(&mut app);
        go(&mut app, true);
        said.extend(frames(&mut app, false, 1));
        go(&mut app, false);
        unload(&mut app, "a");
        logs(&mut app);
        go(&mut app, true);
        said.extend(frames(&mut app, false, 1));
        go(&mut app, false);
        unload(&mut app, "b");
        assert!(loaded(&load(&mut app, "a")));
        logs(&mut app);
        go(&mut app, true);
        said.extend(frames(&mut app, false, 1));
        // `Points` goes on from 11 through the reload and the unload, for
        // both; each `Hp` loses 3 a frame while both run. Without restarts,
        // `a`'s `Ticks` and its entities stay through a reload (its
        // `Startup` spawns one more), and entities stay after an unload;
        // with them, `a` starts again, `b`'s data untouched.
        let expected = if restart {
            [
                "a: points 11 ticks 1 hp 9 in 2",
                "b: points 11 ticks 100 hp 9 in 2",
                "a: points 22 ticks 1 hp 6 in 2",
                "b: points 22 ticks 200 hp 6 in 2",
                "b: points 32 ticks 300 hp -3 in 1",
                "a: points 1 ticks 1 hp 9 in 1",
            ]
        } else {
            [
                "a: points 11 ticks 1 hp 9 in 2",
                "b: points 11 ticks 100 hp 9 in 2",
                "a: points 22 ticks 2 hp 10 in 3",
                "b: points 22 ticks 200 hp 10 in 3",
                "b: points 32 ticks 300 hp 4 in 3",
                "a: points 1 ticks 1 hp 10 in 4",
            ]
        };
        assert_eq!(said, expected, "restart_on_reload: {restart}");
        std::fs::remove_dir_all(&dir).ok();
    }
}

/// Saving keeps one value of a shared type: `Points` once, and each `Hp`
/// once on its entity. Loaded back with the mod saved with it gone, it goes
/// to the other mod using it.
#[test]
fn a_shared_value_is_saved_once() {
    let dir = scratch("save");
    let mut app = game(&dir, |_| {});
    load_mods(
        &mut app,
        &dir,
        &[("a", A, "common@0.1"), ("b", B, "common@0.1")],
    );
    app.world_mut().resource_mut::<Go>().0 = true;
    frames(&mut app, false, 1);
    let saved = oxeon::save::save_mods(app.world_mut());
    let mut resources: Vec<(String, String)> = saved
        .resources
        .iter()
        .map(|r| (r.mod_path.clone(), r.path.clone()))
        .collect();
    resources.sort();
    assert_eq!(
        resources,
        [
            ("a.wasm".to_owned(), "Ticks".to_owned()),
            ("a.wasm".to_owned(), "common@0.1::Points".to_owned()),
            ("b.wasm".to_owned(), "Ticks".to_owned()),
        ]
    );
    let hps: Vec<usize> = saved
        .entities
        .iter()
        .map(|e| {
            e.components
                .iter()
                .filter(|c| c.path.ends_with("::Hp"))
                .count()
        })
        .collect();
    assert_eq!(hps, [1, 1]);
    // Without `a`, `Points` and the `Hp`s load into `b`'s.
    app.world_mut().resource_mut::<Go>().0 = false;
    unload(&mut app, "a");
    app.world_mut().resource_mut::<Go>().0 = true;
    let report = oxeon::save::load_mods(
        app.world_mut(),
        &saved,
        &mut std::collections::HashMap::new(),
    );
    assert_eq!(report.unknown_types, ["a.wasm::Ticks"]);
    logs(&mut app);
    let said = frames(&mut app, false, 1);
    // `Points` 11 + 10; four `Hp`s (7 and 2, left and loaded) less 2.
    assert_eq!(said, ["b: points 21 ticks 200 hp 10 in 4"]);
    std::fs::remove_dir_all(&dir).ok();
}
