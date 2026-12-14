//! Statics in mods: each call of a mod starts from fresh memory, so a
//! `static` that changes (`static mut`, an atomic, a `Mutex`, ...) and
//! `thread_local!` would silently reset; they're refused. Immutable
//! statics and constants work. Programs keep their statics.

use std::time::Duration;

use bevy_app::{App, TaskPoolPlugin};
use bevy_asset::AssetPlugin;
use bevy_ecs::message::Messages;
use bevy_time::{TimePlugin, TimeUpdateStrategy};
use oxeon::prelude::*;

fn game() -> App {
    let mut app = App::new();
    app.add_plugins((
        TaskPoolPlugin::default(),
        TimePlugin,
        AssetPlugin::default(),
        OxeonPlugin::default(),
    ))
    .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(
        100,
    )));
    app.finish();
    app.cleanup();
    app
}

/// Loads the mod `statics.ox` and runs frames until it has loaded or
/// failed: what it reported.
fn load(app: &mut App, source: &str) -> Result<(), String> {
    app.world_mut().write_message(LoadModSource {
        name: "statics.ox".to_owned(),
        source: source.to_owned(),
    });
    for _ in 0..5 {
        app.update();
        let reports: Vec<ModReport> = app
            .world_mut()
            .resource_mut::<Messages<ModReport>>()
            .drain()
            .collect();
        match reports.first() {
            Some(ModReport::Loaded { .. }) => return Ok(()),
            Some(ModReport::Failed(f)) => return Err(f.error.clone()),
            Some(other) => return Err(format!("{other:?}")),
            None => {}
        }
    }
    Err("the mod didn't load".to_owned())
}

/// Runs `frames` frames: what the mod logged.
fn run(app: &mut App, frames: usize) -> Vec<String> {
    let mut all = Vec::new();
    for _ in 0..frames {
        app.update();
        all.extend(
            app.world_mut()
                .resource_mut::<Messages<ModLog>>()
                .drain()
                .map(|l| l.text),
        );
    }
    all
}

/// The mod's compile error, which must name `what` and point to resources.
fn refused(source: &str, what: &str) {
    let options = oxeon_compiler::Options {
        target: oxeon_compiler::Target::Mod,
        ..Default::default()
    };
    let error =
        oxeon_compiler::compile_with_options(source, oxeon_compiler::bevy_prelude(), &options)
            .err()
            .unwrap_or_else(|| panic!("compiled:\n{source}"));
    let error = error
        .iter()
        .find(|d| d.code == Some("static_in_mod"))
        .unwrap_or_else(|| panic!("no `static_in_mod` error: {error:?}"));
    assert!(error.message.contains(what), "{}", error.message);
    let notes = format!("{:?} {:?}", error.notes, error.help);
    assert!(notes.contains("fresh memory"), "{notes}");
    assert!(notes.contains("ResMut<T>"), "{notes}");
    // And a game refuses the mod with it.
    let mut app = game();
    let failed = load(&mut app, source).unwrap_err();
    assert!(failed.contains(what), "{failed}");
}

#[test]
fn a_static_mut_is_refused() {
    refused(
        r#"
static mut COUNT: u32 = 0;
fn tick() { unsafe { COUNT += 1; println!("{}", COUNT); } }
pub fn plugin(app: &mut App) { app.add_systems(Update, tick); }
"#,
        "COUNT",
    );
}

#[test]
fn a_static_atomic_is_refused() {
    refused(
        r#"
use std::sync::atomic::{AtomicU32, Ordering};
static NEXT: AtomicU32 = AtomicU32::new(0);
fn tick() { println!("{}", NEXT.fetch_add(1, Ordering::Relaxed)); }
pub fn plugin(app: &mut App) { app.add_systems(Update, tick); }
"#,
        "NEXT",
    );
}

#[test]
fn a_static_mutex_is_refused() {
    refused(
        r#"
use std::sync::Mutex;
static LOG: Mutex<Vec<u32>> = Mutex::new(Vec::new());
fn tick() { LOG.lock().unwrap().push(1); }
pub fn plugin(app: &mut App) { app.add_systems(Update, tick); }
"#,
        "LOG",
    );
}

#[test]
fn a_static_once_lock_is_refused() {
    refused(
        r#"
use std::sync::OnceLock;
static NAME: OnceLock<u32> = OnceLock::new();
fn tick() { println!("{}", NAME.get_or_init(|| 3)); }
pub fn plugin(app: &mut App) { app.add_systems(Update, tick); }
"#,
        "NAME",
    );
}

#[test]
fn a_static_array_of_atomics_is_refused() {
    refused(
        r#"
use std::sync::atomic::{AtomicBool, Ordering};
static FLAGS: [AtomicBool; 2] = [AtomicBool::new(false), AtomicBool::new(false)];
fn tick() { FLAGS[0].store(true, Ordering::Relaxed); }
pub fn plugin(app: &mut App) { app.add_systems(Update, tick); }
"#,
        "FLAGS",
    );
}

#[test]
fn thread_local_is_refused() {
    refused(
        r#"
use std::cell::Cell;
thread_local! {
    static SEEN: Cell<u32> = Cell::new(0);
}
fn tick() { println!("tick"); }
pub fn plugin(app: &mut App) { app.add_systems(Update, tick); }
"#,
        "thread_local!",
    );
}

#[test]
fn immutable_statics_and_constants_work_in_a_mod() {
    let mut app = game();
    load(
        &mut app,
        r#"
static NAMES: [&str; 2] = ["left", "right"];
static LIMIT: u32 = 7;
const STEP: u32 = 3;
fn tick() { println!("{} {} {}", NAMES[1], LIMIT, STEP * 2); }
pub fn plugin(app: &mut App) { app.add_systems(Update, tick); }
"#,
    )
    .unwrap();
    let logs = run(&mut app, 2);
    assert!(logs.len() >= 2, "{logs:?}");
    assert!(logs.iter().all(|l| l == "right 7 6"), "{logs:?}");
}

#[test]
fn a_program_keeps_its_mutable_statics() {
    let source = r#"
use std::sync::atomic::{AtomicU32, Ordering};
static mut COUNT: u32 = 0;
static NEXT: AtomicU32 = AtomicU32::new(0);
fn main() {
    unsafe { COUNT += 2; }
    NEXT.fetch_add(1, Ordering::Relaxed);
    println!("{} {}", unsafe { COUNT }, NEXT.load(Ordering::Relaxed));
}
"#;
    let options = oxeon_compiler::Options {
        target: oxeon_compiler::Target::Program,
        ..Default::default()
    };
    let compiled = oxeon_compiler::compile_with_options(source, "", &options);
    assert!(compiled.is_ok(), "{:?}", compiled.err());
}
