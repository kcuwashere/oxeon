//! A mod's own resources owning memory (`String`, `Vec`) across frames:
//! the host keeps a copy of the value with what it owns between calls.

use std::sync::Mutex;
use std::time::Duration;

use bevy_app::{App, PostUpdate, TaskPoolPlugin, Update};
use bevy_asset::AssetPlugin;
use bevy_ecs::message::Messages;
use bevy_ecs::prelude::*;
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

/// Loads (or loads again) the mod `owned.ox` and runs frames until it
/// has loaded or failed: what it reported.
fn load(app: &mut App, source: &str) -> Result<(), String> {
    app.world_mut().write_message(LoadModSource {
        name: "owned.ox".to_owned(),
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

fn logs(app: &mut App) -> Vec<String> {
    app.world_mut()
        .resource_mut::<Messages<ModLog>>()
        .drain()
        .map(|l| l.text)
        .collect()
}

/// The reports since the last call (failures of systems among them).
fn reports(app: &mut App) -> Vec<ModReport> {
    app.world_mut()
        .resource_mut::<Messages<ModReport>>()
        .drain()
        .collect()
}

/// Runs `frames` frames: what the mod logged.
fn run(app: &mut App, frames: usize) -> Vec<String> {
    let mut all = Vec::new();
    for _ in 0..frames {
        app.update();
        all.extend(logs(app));
    }
    all
}

const TREE: &str = r#"
#[derive(Clone, Copy, Default)]
struct Row { id: u32, depth: u8 }

#[derive(Resource, Default)]
struct Tree { names: Vec<String>, rows: Vec<Row>, offset: usize, title: String }

fn page(mut tree: ResMut<Tree>) {
    let start = tree.names.len();
    for i in start..start + 100 {
        tree.names.push(format!("e{i}"));
        tree.rows.push(Row { id: i as u32, depth: (i % 3) as u8 });
    }
    tree.offset += 100;
    tree.title.push('#');
    let last = tree.names.last().unwrap();
    let row = tree.rows[tree.offset - 1];
    println!("{} {} {} {} {} {}", tree.names.len(), last, row.id, row.depth, tree.offset, tree.title.len());
}
"#;

static RUST_SAID: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// The same system, as Rust and Bevy run it.
mod rust_tree {
    use super::*;

    #[derive(Clone, Copy, Default)]
    pub struct Row {
        id: u32,
        depth: u8,
    }

    #[derive(Resource, Default)]
    pub struct Tree {
        names: Vec<String>,
        rows: Vec<Row>,
        offset: usize,
        title: String,
    }

    pub fn page(mut tree: ResMut<Tree>) {
        let start = tree.names.len();
        for i in start..start + 100 {
            tree.names.push(format!("e{i}"));
            tree.rows.push(Row {
                id: i as u32,
                depth: (i % 3) as u8,
            });
        }
        tree.offset += 100;
        tree.title.push('#');
        let last = tree.names.last().unwrap();
        let row = tree.rows[tree.offset - 1];
        RUST_SAID.lock().unwrap().push(format!(
            "{} {} {} {} {} {}",
            tree.names.len(),
            last,
            row.id,
            row.depth,
            tree.offset,
            tree.title.len()
        ));
    }
}

#[test]
fn a_resource_keeps_strings_and_vecs_across_frames_as_in_bevy() {
    let mut rust = App::new();
    rust.init_resource::<rust_tree::Tree>()
        .add_systems(Update, rust_tree::page);
    for _ in 0..12 {
        rust.update();
    }
    let expected = RUST_SAID.lock().unwrap().clone();
    assert_eq!(expected.last().unwrap(), "1200 e1199 1199 2 1200 12");

    let mut app = game();
    load(
        &mut app,
        &format!(
            "{TREE}\npub fn plugin(app: &mut App) {{ app.init_resource::<Tree>(); app.add_systems(Update, page); }}"
        ),
    )
    .unwrap();
    let mut said = logs(&mut app);
    said.extend(run(&mut app, 12));
    assert_eq!(said[..12], expected[..], "{:?}", reports(&mut app));
}

#[test]
fn an_inserted_resource_keeps_what_it_owns() {
    let mut app = game();
    load(
        &mut app,
        r#"
#[derive(Resource)]
struct Title { text: String, tags: Vec<String>, best: Option<String> }

fn grow(mut t: ResMut<Title>) {
    t.text.push('!');
    let n = t.tags.len();
    t.tags.push(format!("t{n}"));
    if n == 1 { t.best = Some(t.tags[0].clone()); }
    println!("{} {:?} {:?}", t.text, t.tags, t.best);
}

fn read(t: Res<Title>) { println!("read {}", t.text); }

pub fn plugin(app: &mut App) {
    app.insert_resource(Title { text: String::from("hi"), tags: vec![String::from("a")], best: None });
    app.add_systems(Update, grow);
    app.add_systems(PostUpdate, read);
}
"#,
    )
    .unwrap();
    // (The frame it loaded in ran its systems too.)
    let said = run(&mut app, 2);
    assert_eq!(
        said,
        [
            "hi! [\"a\", \"t1\"] Some(\"a\")",
            "read hi!",
            "hi!! [\"a\", \"t1\", \"t2\"] Some(\"a\")",
            "read hi!!",
            "hi!!! [\"a\", \"t1\", \"t2\", \"t3\"] Some(\"a\")",
            "read hi!!!",
        ],
        "{:?}",
        reports(&mut app)
    );
}

/// A call that fails changes nothing: what it pushed before its panic
/// isn't kept.
#[test]
fn a_failed_call_leaves_the_resource_as_it_was() {
    let mut app = game();
    app.insert_resource(ModFailurePolicy::Always(FailureAction::DisableSystem));
    load(
        &mut app,
        r#"
#[derive(Resource, Default)]
struct Log { lines: Vec<String> }

fn grow(mut l: ResMut<Log>) {
    let n = l.lines.len();
    l.lines.push(format!("line {n}"));
    if n == 2 { panic!("boom"); }
}

fn show(l: Res<Log>) { println!("{} {:?}", l.lines.len(), l.lines.last()); }

pub fn plugin(app: &mut App) {
    app.init_resource::<Log>();
    app.add_systems(Update, grow);
    app.add_systems(PostUpdate, show);
}
"#,
    )
    .unwrap();
    let said: Vec<String> = run(&mut app, 4)
        .into_iter()
        .filter(|l| !l.contains("boom"))
        .collect();
    assert_eq!(
        said,
        [
            "1 Some(\"line 0\")",
            "2 Some(\"line 1\")",
            "2 Some(\"line 1\")",
            "2 Some(\"line 1\")",
        ]
    );
}

const KEEPER: &str = r#"
#[derive(Resource, Default)]
struct Notes { lines: Vec<String> }

fn add(mut n: ResMut<Notes>) {
    let k = n.lines.len();
    n.lines.push(format!("n{k}"));
    println!("{:?}", n.lines);
}

pub fn plugin(app: &mut App) {
    app.init_resource::<Notes>();
    app.add_systems(Update, add);
}
"#;

#[test]
fn a_reload_keeps_the_resource_when_its_type_is_the_same() {
    let mut app = game();
    load(&mut app, KEEPER).unwrap();
    let before = run(&mut app, 2).len();
    load(&mut app, &format!("{KEEPER}\n// changed")).unwrap();
    let said = run(&mut app, 1);
    // Each frame adds one line, before and after the reload.
    let last = said.last().unwrap();
    assert!(
        last.starts_with("[\"n0\", \"n1\", \"n2\"") && last.matches(", ").count() > before,
        "{said:?}"
    );

    // A changed type starts again from its `Default`, as a new resource.
    load(
        &mut app,
        &KEEPER
            .replace("Vec<String>", "Vec<u32>")
            .replace("format!(\"n{k}\")", "k as u32"),
    )
    .unwrap();
    // (The frame it loaded in ran `add` too.)
    let said = run(&mut app, 1);
    assert_eq!(said, ["[0]", "[0, 1]"]);
}

#[test]
fn a_resource_owning_more_than_its_room_fails_the_call() {
    let mut app = game();
    load(
        &mut app,
        r#"
#[derive(Resource)]
struct Big { text: String }

fn double(mut b: ResMut<Big>) {
    let c = b.text.clone();
    b.text.push_str(&c);
    println!("{}", b.text.len());
}

pub fn plugin(app: &mut App) {
    app.insert_resource(Big { text: String::from("x") });
    app.add_systems(Update, double);
}
"#,
    )
    .unwrap();
    let mut said = Vec::new();
    let mut failed = Vec::new();
    for _ in 0..30 {
        app.update();
        said.extend(logs(&mut app));
        failed.extend(reports(&mut app).into_iter().filter_map(|r| match r {
            ModReport::Failed(f) => Some(f.error),
            _ => None,
        }));
    }
    // Up to 8 MiB is kept; 16 MiB and the `String`'s 12 bytes aren't.
    assert!(failed.iter().any(|e| e.contains("16 MiB")), "{failed:?}");
    assert_eq!(said.iter().filter(|l| *l == "16777216").count(), 1);
    assert!(said.contains(&"8388608".to_owned()));
}

#[test]
fn a_resource_owning_memory_with_a_drop_impl_is_refused() {
    let mut app = game();
    let error = load(
        &mut app,
        r#"
#[derive(Resource, Default)]
struct Notes { lines: Vec<String> }

impl Drop for Notes {
    fn drop(&mut self) { println!("dropped"); }
}

fn show(n: Res<Notes>) { println!("{}", n.lines.len()); }

pub fn plugin(app: &mut App) {
    app.init_resource::<Notes>();
    app.add_systems(Update, show);
}
"#,
    )
    .unwrap_err();
    assert!(error.contains("impl Drop"), "{error}");
}

#[test]
fn components_and_messages_owning_memory_are_still_refused() {
    let mut app = game();
    let source = r#"
#[derive(Component)]
struct Tag { name: String }

fn go(mut commands: Commands) { commands.spawn(Tag { name: String::from("x") }); }

pub fn plugin(app: &mut App) { app.add_systems(Update, go); }
"#;
    app.world_mut().write_message(LoadModSource {
        name: "owned.ox".to_owned(),
        source: source.to_owned(),
    });
    let mut all = Vec::new();
    for _ in 0..5 {
        app.update();
        all.extend(reports(&mut app));
    }
    let failed: Vec<String> = all
        .into_iter()
        .filter_map(|r| match r {
            ModReport::Failed(f) => Some(f.error),
            _ => None,
        })
        .collect();
    assert!(
        failed
            .iter()
            .any(|e| e.contains("holds a `String` or a `Vec`") && e.contains("components")),
        "{failed:?}"
    );
}

#[test]
fn a_closure_system_is_refused() {
    let mut app = game();
    let error = load(
        &mut app,
        r#"
pub fn plugin(app: &mut App) {
    let mut seen: Vec<u32> = Vec::new();
    app.add_systems(Update, move || { seen.push(1); println!("{}", seen.len()); });
}
"#,
    )
    .unwrap_err();
    assert!(error.contains("closure"), "{error}");
}

const NESTED: &str = r#"
#[derive(Default)]
struct Inner { s: String }

#[derive(Resource, Default)]
struct S { inner: Inner }

fn grow(mut r: ResMut<S>) {
    r.inner.s.push_str("abcd");
    println!("{}", r.inner.s.len());
}

pub fn plugin(app: &mut App) {
    app.init_resource::<S>();
    app.add_systems(Update, grow);
}
"#;

/// A nested struct that stops owning memory leaves the outer layout as it
/// was (a `String` and three `u32`s are both 12 bytes): the reloaded mod
/// gets a new resource of plain bytes from `Default`, never the bytes of
/// the host's copy (its pointers).
#[test]
fn a_reload_from_owning_to_plain_with_the_same_layout_starts_afresh() {
    let mut app = game();
    load(&mut app, NESTED).unwrap();
    assert_eq!(run(&mut app, 2).last().map(String::as_str), Some("12"));
    let plain = NESTED
        .replace(
            "struct Inner { s: String }",
            "struct Inner { a: u32, b: u32, c: u32 }",
        )
        .replace(
            "r.inner.s.push_str(\"abcd\");\n    println!(\"{}\", r.inner.s.len());",
            "r.inner.a += 1;\n    println!(\"{} {} {}\", r.inner.a, r.inner.b, r.inner.c);",
        );
    load(&mut app, &plain).unwrap();
    let said = run(&mut app, 1);
    assert_eq!(said, ["1 0 0", "2 0 0"], "{:?}", reports(&mut app));
    // And back: a new kept resource, from `Default`.
    load(&mut app, NESTED).unwrap();
    let said = run(&mut app, 1);
    assert_eq!(said, ["4", "8"], "{:?}", reports(&mut app));
}

/// The cap counts what the kept copies own: a call that shrinks one
/// resource and then fails (here its commands don't check) leaves the
/// old copy, and its room stays counted, so another resource can't grow
/// past the cap into it.
#[test]
fn a_failed_call_keeps_its_resources_counted_against_the_cap() {
    let mut app = game();
    app.insert_resource(ModFailurePolicy::Always(FailureAction::DisableSystem));
    load(
        &mut app,
        r#"
#[derive(Resource)]
struct A { v: Vec<u8> }

#[derive(Resource, Default)]
struct B { v: Vec<u8> }

#[derive(Component)]
struct M { n: u32 }

fn shrink(mut a: ResMut<A>, mut commands: Commands) {
    a.v = Vec::new();
    commands.spawn((M { n: 1 }, M { n: 2 }));
}

fn grow(mut b: ResMut<B>) {
    if b.v.is_empty() {
        b.v = vec![7u8; 11 << 20];
    }
}

fn show(a: Res<A>, b: Res<B>) { println!("{} {}", a.v.len(), b.v.len()); }

pub fn plugin(app: &mut App) {
    app.insert_resource(A { v: vec![1u8; 6 << 20] });
    app.init_resource::<B>();
    app.add_systems(Startup, shrink);
    app.add_systems(Update, grow);
    app.add_systems(PostUpdate, show);
}
"#,
    )
    .unwrap();
    let mut said = logs(&mut app);
    let mut failed: Vec<String> = Vec::new();
    for _ in 0..3 {
        app.update();
        said.extend(logs(&mut app));
        failed.extend(reports(&mut app).into_iter().filter_map(|r| match r {
            ModReport::Failed(f) => Some(f.error),
            _ => None,
        }));
    }
    // `shrink` failed, so `A` still owns its 6 MiB; 11 MiB more is over
    // the 16 MiB cap, so `grow` fails too and `B` stays empty.
    assert!(
        failed.iter().any(|e| e.contains("16 MiB")),
        "{failed:?} {said:?}"
    );
    assert!(said.iter().all(|l| l == "6291456 0"), "{said:?}");
}

const ITEMS: &str = r#"
#[derive(Clone, Copy, Debug)]
struct Item { a: u32, b: u32, c: u32 }

#[derive(Resource, Default)]
struct S { v: Vec<Item> }

fn grow(mut s: ResMut<S>) {
    let n = s.v.len() as u32;
    s.v.push(Item { a: n, b: n, c: n });
    println!("{}", s.v.len());
}

pub fn plugin(app: &mut App) {
    app.init_resource::<S>();
    app.add_systems(Update, grow);
}
"#;

/// A `Vec`'s element type changing what it holds (three `u32`s to a
/// `String`, both 12 bytes, so the outer layout, which names `Item` only,
/// is the same) gets a new resource from `Default`, as a Bevy app built
/// again would: the kept bytes are laid out for the old type.
#[test]
fn a_reload_changing_what_a_vec_holds_starts_afresh() {
    let mut app = game();
    load(&mut app, ITEMS).unwrap();
    assert_eq!(run(&mut app, 2).last().map(String::as_str), Some("3"));
    load(
        &mut app,
        &ITEMS
            .replace("#[derive(Clone, Copy, Debug)]", "#[derive(Clone, Debug)]")
            .replace(
                "struct Item { a: u32, b: u32, c: u32 }",
                "struct Item { s: String }",
            )
            .replace("Item { a: n, b: n, c: n }", "Item { s: format!(\"i{n}\") }")
            .replace("println!(\"{}\", s.v.len());", "println!(\"{:?}\", s.v);"),
    )
    .unwrap();
    let said = run(&mut app, 1);
    assert_eq!(
        said,
        [
            "[Item { s: \"i0\" }]",
            "[Item { s: \"i0\" }, Item { s: \"i1\" }]"
        ],
        "{:?}",
        reports(&mut app)
    );
}

static RUST_CHANGED: Mutex<Vec<bool>> = Mutex::new(Vec::new());

/// Change detection as Rust and Bevy do it, for the mods below.
mod rust_changes {
    use super::*;

    #[derive(Resource, Default)]
    pub struct Notes {
        pub lines: Vec<String>,
    }

    pub fn look(n: ResMut<Notes>) {
        let _ = n.lines.len();
    }

    pub fn add(mut n: ResMut<Notes>) {
        n.lines.push(String::from("x"));
    }

    pub fn read(n: Res<Notes>) {
        RUST_CHANGED.lock().unwrap().push(n.is_changed());
    }
}

/// Whether the game's one kept resource changed since `since`, its last
/// change. (Component names are hidden without Bevy's `debug` feature: a
/// kept resource is the dynamic component with a drop function.)
fn resource_changed(app: &mut App, since: &mut Option<bevy_ecs::change_detection::Tick>) -> bool {
    let world = app.world_mut();
    let id = world
        .components()
        .iter_registered()
        .find(|(_, c)| c.type_id().is_none() && c.drop().is_some())
        .map(|(id, _)| id)
        .expect("the resource's component");
    let mut q = world.query::<EntityRef>();
    let changed = q
        .iter(world)
        .find_map(|e| e.get_change_ticks_by_id(id))
        .expect("the resource")
        .changed;
    let was = since.replace(changed);
    was != Some(changed)
}

const NOTES: &str = r#"
#[derive(Resource, Default)]
struct Notes { lines: Vec<String> }

fn look(n: ResMut<Notes>) { let _ = n.lines.len(); }

fn add(mut n: ResMut<Notes>) { n.lines.push(String::from("x")); }

pub fn plugin(app: &mut App) {
    app.init_resource::<Notes>();
    app.add_systems(Update, SYSTEM);
}
"#;

/// A kept resource is marked changed when a system changes it, and not
/// when a system taking `ResMut` only reads it, as in Bevy.
#[test]
fn a_kept_resource_is_changed_only_when_written_as_in_bevy() {
    for (system, rust) in [
        (
            "look",
            rust_changes::look as fn(ResMut<rust_changes::Notes>),
        ),
        ("add", rust_changes::add),
    ] {
        RUST_CHANGED.lock().unwrap().clear();
        let mut bevy = App::new();
        bevy.init_resource::<rust_changes::Notes>()
            .add_systems(Update, rust)
            .add_systems(PostUpdate, rust_changes::read);
        for _ in 0..4 {
            bevy.update();
        }
        // (The first frame sees it added.)
        let expected = RUST_CHANGED.lock().unwrap()[1..].to_vec();
        assert_eq!(expected, [system == "add"; 3], "{system}");

        let mut app = game();
        load(&mut app, &NOTES.replace("SYSTEM", system)).unwrap();
        let mut since = None;
        resource_changed(&mut app, &mut since);
        let mut changed = Vec::new();
        for _ in 0..3 {
            app.update();
            changed.push(resource_changed(&mut app, &mut since));
        }
        assert_eq!(changed, expected, "{system}: {:?}", reports(&mut app));
    }
}
