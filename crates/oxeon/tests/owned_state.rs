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
    load_named(app, "owned.ox", source)
}

/// [`load`], for the mod `name`.
fn load_named(app: &mut App, name: &str, source: &str) -> Result<(), String> {
    app.world_mut().write_message(LoadModSource {
        name: name.to_owned(),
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

/// Loads the mod `owned.ox` and runs frames until it has loaded (its
/// systems running in that frame), then `frames` more: what it logged,
/// and the failures of its systems (those in the frame it loaded in
/// too, which [`load`] drops).
fn load_and_run(app: &mut App, source: &str, frames: usize) -> (Vec<String>, Vec<String>) {
    app.insert_resource(ModFailurePolicy::Always(FailureAction::DisableSystem));
    app.world_mut().write_message(LoadModSource {
        name: "owned.ox".to_owned(),
        source: source.to_owned(),
    });
    let (mut said, mut failed) = (Vec::new(), Vec::new());
    let mut loaded = None;
    for frame in 0..frames + 10 {
        if loaded.is_some_and(|at| frame > at + frames) {
            break;
        }
        app.update();
        said.extend(logs(app));
        failed.extend(reports(app).into_iter().filter_map(|r| match r {
            ModReport::Failed(f) => Some(f.error),
            ModReport::Loaded { .. } => {
                loaded = Some(frame);
                None
            }
            r => Some(format!("{r:?}")),
        }));
    }
    assert!(loaded.is_some(), "{failed:?}");
    (said, failed)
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

const NOTE_MESSAGES: &str = r#"
#[derive(Message, Clone)]
struct Note { text: String, nums: Vec<u32>, tags: Vec<String>, by: Option<String> }

#[derive(Resource, Default)]
struct Count { n: u32 }

fn write(mut c: ResMut<Count>, mut w: MessageWriter<Note>) {
    c.n += 1;
    let mut nums = Vec::new();
    for i in 0..c.n { nums.push(i * 10); }
    let tags = vec![format!("t{}", c.n), String::from("x")];
    w.write(Note { text: format!("note {}", c.n), nums, tags, by: Some(String::from("w")) });
    if c.n == 2 {
        w.write(Note { text: String::from("extra"), nums: Vec::new(), tags: Vec::new(), by: None });
    }
}

fn first(mut r: MessageReader<Note>) {
    for n in r.read() { println!("first {} {:?} {:?} {:?}", n.text, n.nums, n.tags, n.by); }
}

fn second(mut r: MessageReader<Note>) {
    for n in r.read() {
        let sum: u32 = n.nums.iter().sum();
        println!("second {} {} {} {}", n.text.len(), n.nums.len(), sum, n.tags.len());
    }
}
"#;

static RUST_NOTES: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// [`NOTE_MESSAGES`], as Rust and Bevy run it.
mod rust_notes {
    use super::*;

    #[derive(Message, Clone)]
    pub struct Note {
        text: String,
        nums: Vec<u32>,
        tags: Vec<String>,
        by: Option<String>,
    }

    #[derive(Resource, Default)]
    pub struct Count {
        n: u32,
    }

    pub fn write(mut c: ResMut<Count>, mut w: MessageWriter<Note>) {
        c.n += 1;
        let nums = (0..c.n).map(|i| i * 10).collect();
        let tags = vec![format!("t{}", c.n), String::from("x")];
        w.write(Note {
            text: format!("note {}", c.n),
            nums,
            tags,
            by: Some(String::from("w")),
        });
        if c.n == 2 {
            w.write(Note {
                text: String::from("extra"),
                nums: Vec::new(),
                tags: Vec::new(),
                by: None,
            });
        }
    }

    pub fn first(mut r: MessageReader<Note>) {
        for n in r.read() {
            RUST_NOTES.lock().unwrap().push(format!(
                "first {} {:?} {:?} {:?}",
                n.text, n.nums, n.tags, n.by
            ));
        }
    }

    pub fn second(mut r: MessageReader<Note>) {
        for n in r.read() {
            let sum: u32 = n.nums.iter().sum();
            RUST_NOTES.lock().unwrap().push(format!(
                "second {} {} {} {}",
                n.text.len(),
                n.nums.len(),
                sum,
                n.tags.len()
            ));
        }
    }
}

/// A mod's own message holding `String`s and `Vec`s: written by one
/// system, each reader gets its own copy, as in Bevy.
#[test]
fn a_message_owning_memory_reaches_each_reader_as_in_bevy() {
    let mut rust = App::new();
    rust.add_message::<rust_notes::Note>()
        .init_resource::<rust_notes::Count>()
        .add_systems(
            Update,
            (rust_notes::write, rust_notes::first, rust_notes::second).chain(),
        );
    for _ in 0..3 {
        rust.update();
    }
    let expected = RUST_NOTES.lock().unwrap().clone();
    assert_eq!(
        expected,
        [
            "first note 1 [0] [\"t1\", \"x\"] Some(\"w\")",
            "second 6 1 0 2",
            "first note 2 [0, 10] [\"t2\", \"x\"] Some(\"w\")",
            "first extra [] [] None",
            "second 6 2 10 2",
            "second 5 0 0 0",
            "first note 3 [0, 10, 20] [\"t3\", \"x\"] Some(\"w\")",
            "second 6 3 30 2",
        ]
    );
    let source = format!(
        "{NOTE_MESSAGES}\npub fn plugin(app: &mut App) {{ app.add_message::<Note>(); app.init_resource::<Count>(); app.add_systems(Update, (write, first, second).chain()); }}"
    );
    let (said, failed) = load_and_run(&mut game(), &source, 2);
    assert!(failed.is_empty(), "{failed:?}");
    assert_eq!(said, expected);
}

/// An observer of a mod's own event holding a `String` (and a `Vec` of
/// them) gets its own copy, as in Bevy.
#[test]
fn an_observer_gets_an_event_owning_memory() {
    #[derive(Event)]
    struct Said {
        text: String,
        words: Vec<String>,
    }
    static RUST: Mutex<Vec<String>> = Mutex::new(Vec::new());
    let mut rust = App::new();
    rust.add_observer(|s: On<Said>| {
        RUST.lock()
            .unwrap()
            .push(format!("heard {} {:?}", s.text, s.words));
    })
    .add_observer(|s: On<Said>| {
        RUST.lock().unwrap().push(format!("len {}", s.text.len()));
    })
    .add_systems(Update, |mut commands: Commands| {
        commands.trigger(Said {
            text: String::from("hello there"),
            words: vec![String::from("hello"), String::from("there")],
        });
    });
    rust.update();
    let expected = RUST.lock().unwrap().clone();
    assert_eq!(
        expected,
        ["heard hello there [\"hello\", \"there\"]", "len 11"]
    );
    let source = r#"
#[derive(Event)]
struct Said { text: String, words: Vec<String> }

fn heard(s: On<Said>) { println!("heard {} {:?}", s.text, s.words); }
fn len(s: On<Said>) { println!("len {}", s.text.len()); }

fn say(mut commands: Commands) {
    let words = vec![String::from("hello"), String::from("there")];
    commands.trigger(Said { text: String::from("hello there"), words });
}

pub fn plugin(app: &mut App) {
    app.add_observer(heard);
    app.add_observer(len);
    app.add_systems(Update, say);
}
"#;
    let (said, failed) = load_and_run(&mut game(), source, 0);
    assert!(failed.is_empty(), "{failed:?}");
    assert_eq!(said[..2], expected[..]);
}

/// What a message owns counts against its writer's room only while Bevy
/// keeps the message (the frame it's written in and the next): 1 MiB a
/// frame for 40 frames stays within 16 MiB. An event's, until its
/// observers ran.
#[test]
fn messages_and_events_free_their_room() {
    let source = r#"
#[derive(Message, Clone)]
struct Blob { data: Vec<u8> }

#[derive(Event)]
struct Shout { data: Vec<u8> }

fn write(mut w: MessageWriter<Blob>, mut commands: Commands) {
    w.write(Blob { data: vec![7u8; 1 << 20] });
    commands.trigger(Shout { data: vec![1u8; 1 << 20] });
}

fn read(mut r: MessageReader<Blob>) {
    for b in r.read() { println!("{}", b.data.len()); }
}

fn heard(s: On<Shout>) { if s.data.len() != 1 << 20 { println!("short"); } }

pub fn plugin(app: &mut App) {
    app.add_message::<Blob>();
    app.add_observer(heard);
    app.add_systems(Update, (write, read).chain());
}
"#;
    let (said, failed) = load_and_run(&mut game(), source, 40);
    assert!(failed.is_empty(), "{failed:?}");
    assert!(said.len() >= 40, "{}", said.len());
    assert!(said.iter().all(|l| l == "1048576"), "{said:?}");
}

/// Messages a mod writes owning more than the room left fail that call
/// with the cap; its other systems keep running.
#[test]
fn messages_over_the_cap_fail_the_call_only() {
    let source = r#"
#[derive(Message, Clone)]
struct Blob { data: Vec<u8> }

#[derive(Resource, Default)]
struct N { n: u32, ticks: u32 }

fn write(mut c: ResMut<N>, mut w: MessageWriter<Blob>) {
    c.n += 1;
    for _ in 0..c.n { w.write(Blob { data: vec![7u8; 5 << 20] }); }
}

fn read(mut r: MessageReader<Blob>) {
    for b in r.read() { println!("read {}", b.data.len()); }
}

fn tick(mut c: ResMut<N>) { c.ticks += 1; if c.ticks <= 5 { println!("tick {}", c.ticks); } }

pub fn plugin(app: &mut App) {
    app.add_message::<Blob>();
    app.init_resource::<N>();
    app.add_systems(Update, (write, read, tick).chain());
}
"#;
    let (said, failed) = load_and_run(&mut game(), source, 5);
    // 5 MiB, then 10 more beside it; 15 more beside the 10 would be 25.
    assert_eq!(failed.len(), 1, "{failed:?}");
    assert!(
        failed[0].contains("messages, events and systems' `Local`s would own more than 16 MiB"),
        "{failed:?}"
    );
    let reads = said.iter().filter(|l| l.starts_with("read ")).count();
    assert_eq!(reads, 3, "{said:?}");
    let ticks: Vec<&String> = said.iter().filter(|l| l.starts_with("tick ")).collect();
    assert_eq!(ticks, ["tick 1", "tick 2", "tick 3", "tick 4", "tick 5"]);
}

/// A writer reloaded, or unloaded, while its message is still in Bevy's
/// two-frame window frees that message's room once: the next version
/// (of the same path) can write up to the cap, nothing is freed twice.
#[test]
fn a_writer_reloaded_or_unloaded_with_its_message_in_flight_frees_the_room() {
    let writer = |mb: u32| {
        format!(
            r#"
#[derive(Message, Clone)]
struct Blob {{ data: Vec<u8> }}

fn write(mut done: Local<bool>, mut w: MessageWriter<Blob>) {{
    if !*done {{
        *done = true;
        w.write(Blob {{ data: vec![7u8; {mb} << 20] }});
    }}
}}

fn read(mut r: MessageReader<Blob>) {{
    for b in r.read() {{
        if b.data.len() == 15 << 20 {{ println!("ok"); }} else {{ println!("old"); }}
    }}
}}

pub fn plugin(app: &mut App) {{
    app.add_message::<Blob>();
    app.add_systems(Update, (write, read).chain());
}}
"#
        )
    };
    for unloading in [false, true] {
        let mut app = game();
        let (_, failed) = load_and_run(&mut app, &writer(10), 0);
        assert!(failed.is_empty(), "{failed:?}");
        if unloading {
            app.world_mut().write_message(UnloadMod {
                name: "owned.ox".to_owned(),
            });
            app.update();
            logs(&mut app);
        }
        // 10 MiB are still in flight; 15 more fit only if they're freed.
        let (said, failed) = load_and_run(&mut app, &writer(15), 8);
        assert!(failed.is_empty(), "unloading {unloading}: {failed:?}");
        assert_eq!(
            said.iter().filter(|l| *l == "ok").count(),
            1,
            "unloading {unloading}: {said:?}"
        );
        // The room is whole again: another 15 MiB, once more.
        let (said, failed) = load_and_run(&mut app, &writer(15), 8);
        assert!(failed.is_empty(), "unloading {unloading}: {failed:?}");
        assert_eq!(
            said.iter().filter(|l| *l == "ok").count(),
            1,
            "unloading {unloading}: {said:?}"
        );
    }
}

/// An event owning memory frees its room whatever happens to it: an
/// observer that fails, a trigger nested in an observer, no observer at
/// all. 1 MiB each, 40 frames: a leak would pass the 16 MiB cap. The
/// mod's other systems keep running.
#[test]
fn events_owning_memory_free_their_room_however_they_end() {
    let source = r#"
#[derive(Event)]
struct Bad { data: Vec<u8> }

#[derive(Event)]
struct Outer { data: Vec<u8> }

#[derive(Event)]
struct Inner { data: Vec<u8> }

#[derive(Event)]
struct Lonely { data: Vec<u8> }

fn trigger(mut commands: Commands) {
    commands.trigger(Bad { data: vec![1u8; 1 << 20] });
    commands.trigger(Outer { data: vec![2u8; 1 << 20] });
    commands.trigger(Lonely { data: vec![3u8; 1 << 20] });
}

fn bad(b: On<Bad>) {
    let v: Vec<u8> = Vec::new();
    println!("unreachable {}", v[b.data.len()]);
}

fn outer(o: On<Outer>, mut commands: Commands) {
    commands.trigger(Inner { data: vec![4u8; o.data.len()] });
}

fn inner(i: On<Inner>) { if i.data.len() == 1 << 20 { println!("inner"); } }

fn tick() { println!("tick"); }

pub fn plugin(app: &mut App) {
    app.add_observer(bad);
    app.add_observer(outer);
    app.add_observer(inner);
    app.add_systems(Update, (trigger, tick));
}
"#;
    let (said, failed) = load_and_run(&mut game(), source, 40);
    assert!(failed.iter().all(|f| !f.contains("16 MiB")), "{failed:?}");
    assert!(
        said.iter().filter(|l| *l == "tick").count() >= 40,
        "{said:?}"
    );
    assert!(
        said.iter().filter(|l| *l == "inner").count() >= 30,
        "{said:?}"
    );
}

/// A message or event owning memory with an `impl Drop` is refused, as
/// for resources and components: the host keeps the copy, and doesn't
/// drop it in the mod.
#[test]
fn a_message_or_event_owning_memory_with_a_drop_impl_is_refused() {
    for derive in ["Message, Clone", "Event"] {
        let mut app = game();
        let error = load(
            &mut app,
            &format!(
                r#"
#[derive({derive})]
struct Note {{ text: String }}

impl Drop for Note {{
    fn drop(&mut self) {{ println!("dropped"); }}
}}

pub fn plugin(app: &mut App) {{}}
"#
            ),
        )
        .unwrap_err();
        assert!(
            error.contains("`Note` holds a `String` or a `Vec` and has an `impl Drop`"),
            "{error}"
        );
    }
}

/// Two mods declaring the same message, laid out the same all the way
/// down, share it: one's reader gets the other's `String`s.
#[test]
fn mods_share_a_message_owning_memory() {
    let decl = "#[derive(Message, Clone)]\nstruct Line { text: String, parts: Vec<String> }\n";
    let mut app = game();
    load_named(
        &mut app,
        "reader.ox",
        &format!(
            "{decl}\nfn read(mut r: MessageReader<Line>) {{ for l in r.read() {{ println!(\"got {{}} {{:?}}\", l.text, l.parts); }} }}\npub fn plugin(app: &mut App) {{ app.add_message::<Line>(); app.add_systems(Update, read); }}"
        ),
    )
    .unwrap();
    load_named(
        &mut app,
        "writer.ox",
        &format!(
            "{decl}\nfn write(mut w: MessageWriter<Line>) {{ w.write(Line {{ text: String::from(\"hi\"), parts: vec![String::from(\"a\")] }}); }}\npub fn plugin(app: &mut App) {{ app.add_message::<Line>(); app.add_systems(Update, write); }}"
        ),
    )
    .unwrap();
    let said = run(&mut app, 3);
    assert!(
        said.iter().filter(|l| *l == "got hi [\"a\"]").count() >= 2,
        "{said:?} {:?}",
        reports(&mut app)
    );
}

/// A closure in `add_systems` runs as a system, keeping what it
/// captured from frame to frame (a `Vec` here), as Bevy's `FnMut`
/// systems do.
#[test]
fn a_closure_system_keeps_its_captures() {
    let mut app = game();
    load(
        &mut app,
        r#"
pub fn plugin(app: &mut App) {
    let mut seen: Vec<u32> = Vec::new();
    app.add_systems(Update, move || { seen.push(1); println!("{}", seen.len()); });
}
"#,
    )
    .unwrap();
    let mut said = logs(&mut app);
    said.extend(run(&mut app, 2));
    assert_eq!(said, ["1", "2", "3"], "{:?}", reports(&mut app));
}

static RUST_CLOSURES: Mutex<Vec<String>> = Mutex::new(Vec::new());

#[derive(Component)]
struct Hp(u32);

/// The closure systems of `CLOSURES`, in Rust: what Bevy prints.
fn rust_closures(app: &mut App) {
    fn named() {
        RUST_CLOSURES.lock().unwrap().push("named".to_owned());
    }
    let start = 7u32;
    app.add_systems(bevy_app::Startup, move |mut commands: Commands| {
        commands.spawn(Hp(start));
    });
    let mut n = 0u32;
    app.add_systems(Update, move || {
        n += 1;
        RUST_CLOSURES.lock().unwrap().push(format!("count {n}"));
    });
    let mut other = 100u32;
    app.add_systems(Update, move || {
        other += 1;
        RUST_CLOSURES.lock().unwrap().push(format!("other {other}"));
    });
    let mut s = String::from("a");
    app.add_systems(
        Update,
        (
            move || {
                s.push('b');
                RUST_CLOSURES.lock().unwrap().push(format!("s {s}"));
            },
            named,
        )
            .chain(),
    );
    let step = 2u32;
    app.add_systems(
        Update,
        (move |mut q: Query<&mut Hp>| {
            for mut hp in &mut q {
                hp.0 += step;
                RUST_CLOSURES.lock().unwrap().push(format!("hp {}", hp.0));
            }
        })
        .after(named),
    );
}

const CLOSURES: &str = r#"
#[derive(Component)]
struct Hp(u32);

fn named() {
    println!("named");
}

pub fn plugin(app: &mut App) {
    let start = 7u32;
    app.add_systems(Startup, move |mut commands: Commands| {
        commands.spawn(Hp(start));
    });
    let mut n = 0u32;
    app.add_systems(Update, move || {
        n += 1;
        println!("count {n}");
    });
    let mut other = 100u32;
    app.add_systems(Update, move || {
        other += 1;
        println!("other {other}");
    });
    let mut s = String::from("a");
    app.add_systems(Update, (move || {
        s.push('b');
        println!("s {s}");
    }, named).chain());
    let step = 2u32;
    app.add_systems(Update, (move |mut q: Query<&mut Hp>| {
        for mut hp in &mut q {
            hp.0 += step;
            println!("hp {}", hp.0);
        }
    }).after(named));
}
"#;

/// Closures as systems, as Bevy runs them: each its own system with its
/// own captures (two counters apart), with and without system parameters
/// (`Commands`, `Query`), in a `chain` with a named function and ordered
/// `after` one; what they change of their captures kept across frames.
#[test]
fn closure_systems_run_as_in_bevy() {
    let mut bevy = App::new();
    rust_closures(&mut bevy);
    for _ in 0..3 {
        bevy.update();
    }
    let expected = RUST_CLOSURES.lock().unwrap().clone();
    assert!(expected.contains(&"s abbb".to_owned()), "{expected:?}");
    assert!(expected.contains(&"hp 13".to_owned()), "{expected:?}");

    let mut app = game();
    load(&mut app, CLOSURES).unwrap();
    let mut said = logs(&mut app);
    said.extend(run(&mut app, 2));
    assert_eq!(
        sorted(said.clone()),
        sorted(expected),
        "{:?}",
        reports(&mut app)
    );
    // In order where the order says so: `s` before `named` before `hp`.
    let at = |l: &str| said.iter().position(|s| s == l).unwrap();
    assert!(
        at("s ab") < at("named") && at("named") < at("hp 9"),
        "{said:?}"
    );
}

fn sorted(mut v: Vec<String>) -> Vec<String> {
    v.sort();
    v
}

/// A reload makes the closure systems anew: their captures start again
/// from what the new `plugin` gives.
#[test]
fn a_reload_starts_closure_captures_again() {
    let source = r#"
pub fn plugin(app: &mut App) {
    let mut n = 0u32;
    let mut s = String::new();
    app.add_systems(Update, move || {
        n += 1;
        s.push('x');
        println!("{n} {s}");
    });
}
"#;
    let mut app = game();
    load(&mut app, source).unwrap();
    let mut said = logs(&mut app);
    said.extend(run(&mut app, 2));
    assert_eq!(said, ["1 x", "2 xx", "3 xxx"]);
    load(&mut app, &format!("{source}\n// changed")).unwrap();
    let mut said = logs(&mut app);
    said.extend(run(&mut app, 1));
    // (The old version ran in the frame the new one loaded in.)
    assert_eq!(said, ["4 xxxx", "1 x", "2 xx"]);
}

/// Closures chained with each other run in order, beside one capturing
/// a value whose type has `impl Drop`.
#[test]
fn chained_closures_run_in_order() {
    let source = r#"
struct Loud(u32);
impl Drop for Loud {
    fn drop(&mut self) { println!("drop {}", self.0); }
}

pub fn plugin(app: &mut App) {
    let mut n = 0u32;
    let m = 5u32;
    app.add_systems(Update, (move || { n += 1; println!("first {n}"); }, move || {
        println!("then {m}");
    }).chain());
    let loud = Loud(5);
    app.add_systems(Update, move || { let loud = &loud; println!("loud {}", loud.0); });
}
"#;
    let mut app = game();
    load(&mut app, source).unwrap();
    let mut said = logs(&mut app);
    said.extend(run(&mut app, 2));
    let in_order: Vec<_> = said.iter().filter(|l| !l.starts_with("loud")).collect();
    assert_eq!(
        in_order,
        [
            "first 1", "then 5", "first 2", "then 5", "first 3", "then 5"
        ],
        "{:?}",
        reports(&mut app)
    );
    assert_eq!(
        said.iter().filter(|l| *l == "loud 5").count(),
        3,
        "{said:?}"
    );
}

/// What closure systems capture counts toward the mod's 16 MiB with its
/// resources and `Local`s: one owning more alone, or two owning more
/// together, fail with the cap's message.
#[test]
fn closure_captures_over_the_cap_are_refused() {
    let grow = |name: &str, doublings: u32| {
        format!(
            "let mut {name} = String::from(\"xxxxxxxx\");\n    for _ in 0..{doublings} {{ let c = {name}.clone(); {name}.push_str(&c); }}\n    app.add_systems(Update, move || println!(\"{name} {{}}\", {name}.len()));\n"
        )
    };
    // 16 MiB, plus the closure's own bytes; then 8 MiB twice.
    for (body, ran) in [
        (grow("one", 21), None),
        (
            format!("{}    {}", grow("a", 20), grow("b", 20)),
            Some("a 8388608"),
        ),
    ] {
        let (said, failed) = load_and_run(
            &mut game(),
            &format!("pub fn plugin(app: &mut App) {{\n    {body}}}"),
            3,
        );
        assert_eq!(failed.len(), 1, "{failed:?} {said:?}");
        assert!(failed[0].contains("more than 16 MiB"), "{failed:?}");
        // (How many frames ran it depends on when the mod loaded.)
        match ran {
            Some(line) => assert!(
                said.len() >= 2 && said.iter().all(|l| l == line),
                "{said:?} {failed:?}"
            ),
            None => assert!(said.is_empty(), "{said:?}"),
        }
    }
}

/// A closure whose `add_systems` sits under an `if` that doesn't run has
/// no captures: it fails, saying so, while the mod's other systems run.
#[test]
fn a_closure_system_whose_add_systems_didnt_run_fails() {
    let (said, failed) = load_and_run(
        &mut game(),
        r#"
fn other() { println!("other"); }

pub fn plugin(app: &mut App) {
    let n = 3u32;
    let s = String::from("x");
    if n > 5 {
        app.add_systems(Update, move || println!("never {s}"));
    }
    app.add_systems(Update, other);
}
"#,
        2,
    );
    assert!(
        said.len() >= 2 && said.iter().all(|l| l == "other"),
        "{said:?} {failed:?}"
    );
    assert_eq!(failed.len(), 1, "{failed:?}");
    assert!(failed[0].contains("didn't run in `plugin`"), "{failed:?}");
}

/// Each closure system keeps its own captures, and each mod its own
/// systems: two counters in one mod and one in another count apart.
#[test]
fn closure_counters_are_kept_apart_per_system_and_mod() {
    let mut app = game();
    load(
        &mut app,
        r#"
pub fn plugin(app: &mut App) {
    let mut a = 0u32;
    app.add_systems(Update, move || { a += 1; println!("a {a}"); });
    let mut b = 10u32;
    app.add_systems(Update, (move || { b += 10; println!("b {b}"); }).after(other));
}
fn other() {}
"#,
    )
    .unwrap();
    let mut said = logs(&mut app);
    load_named(
        &mut app,
        "second.ox",
        r#"
pub fn plugin(app: &mut App) {
    let mut a = 100u32;
    app.add_systems(Update, move || { a += 100; println!("second {a}"); });
}
"#,
    )
    .unwrap();
    said.extend(logs(&mut app));
    said.extend(run(&mut app, 2));
    let lines = |prefix: &str| {
        said.iter()
            .filter(|l| l.starts_with(prefix))
            .cloned()
            .collect::<Vec<_>>()
    };
    assert_eq!(lines("a "), ["a 1", "a 2", "a 3", "a 4", "a 5"], "{said:?}");
    assert_eq!(
        lines("b "),
        ["b 20", "b 30", "b 40", "b 50", "b 60"],
        "{said:?}"
    );
    assert_eq!(
        lines("second "),
        ["second 200", "second 300", "second 400"],
        "{said:?}"
    );
}

/// A closure system `plugin` could add more than once is refused, as one
/// value of its captures is kept while Bevy adds a system per call: under
/// a loop, or in a helper called twice (also through a non-unique
/// plugin). Under an `if` it's added once at most, and allowed.
#[test]
fn a_closure_system_added_more_than_once_is_refused() {
    for (source, where_) in [
        (
            "pub fn plugin(app: &mut App) {\n    for i in 0..2u32 {\n        app.add_systems(Update, move || println!(\"{i}\"));\n    }\n}",
            "under `for`",
        ),
        (
            "fn setup(app: &mut App, n: u32) {\n    app.add_systems(Update, move || println!(\"{n}\"));\n}\npub fn plugin(app: &mut App) {\n    setup(app, 1);\n    setup(app, 2);\n}",
            "in `setup`, which is called more than once",
        ),
        (
            "fn setup(app: &mut App) {\n    let mut n = 0u32;\n    app.add_systems(Update, move || { n += 1; });\n}\nfn outer(app: &mut App) { setup(app); }\npub fn plugin(app: &mut App) {\n    outer(app);\n    outer(app);\n}",
            "in `outer`, which is called more than once",
        ),
        (
            "fn setup(app: &mut App) {\n    let n = 1u32;\n    app.add_systems(Update, move || println!(\"{n}\"));\n}\npub fn plugin(app: &mut App) {\n    let mut i = 0;\n    while i < 2 { setup(app); i += 1; }\n}",
            "under `while`",
        ),
    ] {
        let mut app = game();
        let error = load(&mut app, source).unwrap_err();
        assert!(error.contains(where_), "{source}\n{error}");
        assert!(
            error.contains("Bevy adds one system per call")
                && error.contains("registrations once")
                && error.contains("plugin_registered_once"),
            "{error}"
        );
    }
    let (said, failed) = load_and_run(
        &mut game(),
        "pub fn plugin(app: &mut App) {\n    let n = 2u32;\n    if n > 1 {\n        app.add_systems(Update, move || println!(\"if {n}\"));\n    } else {\n        app.add_systems(Update, move || println!(\"else {n}\"));\n    }\n}",
        3,
    );
    assert!(
        said.len() >= 2 && said.iter().all(|l| l == "if 2"),
        "{said:?} {failed:?}"
    );
    // (The `else`'s closure didn't run, so it has no captures.)
    assert_eq!(failed.len(), 1, "{failed:?}");
    assert!(failed[0].contains("didn't run"), "{failed:?}");
}

/// A closure system's captures are `'static`, as Bevy's systems are: one
/// borrowing a local, or moving in a reference to one, is refused with
/// rustc's error (E0373, E0597); one consuming its captures is `FnOnce`
/// (E0525).
#[test]
fn closure_systems_borrowing_locals_are_refused() {
    for (body, code) in [
        (
            "let n = 1u32;\n    app.add_systems(Update, || println!(\"{n}\"));",
            "E0373",
        ),
        (
            "let s = String::from(\"a\");\n    let r = &s;\n    app.add_systems(Update, move || println!(\"{r}\"));",
            "E0597",
        ),
        (
            "let s = String::from(\"a\");\n    app.add_systems(Update, move || drop(s));",
            "E0525",
        ),
    ] {
        let mut app = game();
        let error = load(
            &mut app,
            &format!("pub fn plugin(app: &mut App) {{\n    {body}\n}}"),
        )
        .unwrap_err();
        assert!(error.contains(code), "{code}: {error}");
    }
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

// `Local<T>`: a system's own value, kept by the host between calls as a
// resource owning memory is.

static RUST_LOCALS: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// The same systems, as Rust and Bevy run them.
mod rust_locals {
    use super::*;

    #[derive(Default)]
    pub struct Seen {
        names: Vec<String>,
        total: u32,
    }

    pub fn count(mut n: Local<u32>) {
        *n += 1;
        RUST_LOCALS.lock().unwrap().push(format!("count {}", *n));
    }

    pub fn names(mut s: Local<String>, mut v: Local<Vec<u32>>, mut seen: Local<Seen>) {
        s.push('a');
        let len = v.len() as u32;
        v.push(len * 10);
        seen.total += v.len() as u32;
        let k = seen.names.len();
        seen.names.push(format!("n{k}"));
        RUST_LOCALS.lock().unwrap().push(format!(
            "names {} {:?} {} {:?}",
            *s,
            *v,
            seen.total,
            seen.names.last()
        ));
    }
}

const LOCALS: &str = r#"
#[derive(Default)]
struct Seen { names: Vec<String>, total: u32 }

fn count(mut n: Local<u32>) {
    *n += 1;
    println!("count {}", *n);
}

fn names(mut s: Local<String>, mut v: Local<Vec<u32>>, mut seen: Local<Seen>) {
    s.push('a');
    let len = v.len() as u32;
    v.push(len * 10);
    seen.total += v.len() as u32;
    let k = seen.names.len();
    seen.names.push(format!("n{k}"));
    println!("names {} {:?} {} {:?}", *s, *v, seen.total, seen.names.last());
}

pub fn plugin(app: &mut App) {
    app.add_systems(Update, (count, count, names));
    app.add_systems(PostUpdate, count);
}
"#;

/// Each system has its own `Local`s, starting from `Default` and kept
/// across frames: the same function added twice, or to two schedules,
/// has one each, as in Bevy.
#[test]
fn locals_are_kept_per_system_across_frames_as_in_bevy() {
    let mut bevy = App::new();
    bevy.add_systems(
        Update,
        (rust_locals::count, rust_locals::count, rust_locals::names),
    )
    .add_systems(PostUpdate, rust_locals::count);
    for _ in 0..4 {
        bevy.update();
    }
    let mut expected = RUST_LOCALS.lock().unwrap().clone();
    assert!(expected.contains(&"names aaaa [0, 10, 20, 30] 10 Some(\"n3\")".to_owned()));
    assert_eq!(expected.iter().filter(|l| *l == "count 4").count(), 3);

    let mut app = game();
    load(&mut app, LOCALS).unwrap();
    // (The frame it loaded in ran its systems too.)
    let mut said = logs(&mut app);
    said.extend(run(&mut app, 3));
    said.sort();
    expected.sort();
    assert_eq!(said, expected, "{:?}", reports(&mut app));
}

/// A reload starts each `Local` again from `Default` (its type may have
/// changed); the mod's resources are kept.
#[test]
fn a_reload_starts_locals_again() {
    let source = r#"
fn count(mut n: Local<u32>, mut s: Local<String>) {
    *n += 1;
    s.push('x');
    println!("{} {}", *n, *s);
}

pub fn plugin(app: &mut App) { app.add_systems(Update, count); }
"#;
    let mut app = game();
    load(&mut app, source).unwrap();
    let mut said = logs(&mut app);
    said.extend(run(&mut app, 2));
    assert_eq!(said, ["1 x", "2 xx", "3 xxx"]);
    load(&mut app, &format!("{source}\n// changed")).unwrap();
    let mut said = logs(&mut app);
    said.extend(run(&mut app, 1));
    // (The old version ran in the frame the new one loaded in.)
    assert_eq!(said, ["4 xxxx", "1 x", "2 xx"]);
}

/// A reload lets go of the old systems' `Local`s (without `Drop` too):
/// what they owned no longer counts, so the new version has the whole
/// 16 MiB, as after an unload.
#[test]
fn a_reload_lets_go_of_the_old_locals() {
    let source = r#"
fn grow(mut s: Local<String>) {
    if s.is_empty() {
        s.push_str("xxxxxxxx");
    } else if s.len() < (8 << 20) {
        let c = s.clone();
        s.push_str(&c);
    }
    println!("{}", s.len());
}

pub fn plugin(app: &mut App) { app.add_systems(Update, grow); }
"#;
    let mut app = game();
    // 8 MiB each version: 16 together, past the cap if the old counted.
    let (said, failed) = load_and_run(&mut app, source, 25);
    assert!(failed.is_empty(), "{failed:?}");
    assert_eq!(said.last().map(String::as_str), Some("8388608"));
    load(&mut app, &format!("{source}\n// changed")).unwrap();
    let mut said = logs(&mut app);
    let mut failed = Vec::new();
    for _ in 0..25 {
        app.update();
        said.extend(logs(&mut app));
        failed.extend(reports(&mut app).into_iter().filter_map(|r| match r {
            ModReport::Failed(f) => Some(f.error),
            _ => None,
        }));
    }
    assert!(failed.is_empty(), "{failed:?}");
    assert_eq!(said.last().map(String::as_str), Some("8388608"));
}

/// Locals count toward the mod's 16 MiB with its resources; a call that
/// fails (here, growing past it) leaves its `Local`s as the last call
/// left them, still counted.
#[test]
fn locals_count_toward_the_cap_and_a_failed_call_keeps_them() {
    let mut app = game();
    app.insert_resource(ModFailurePolicy::Always(FailureAction::DisableSystem));
    load(
        &mut app,
        r#"
#[derive(Resource, Default)]
struct Other { text: String }

fn big(mut s: Local<String>) {
    if s.is_empty() {
        s.push_str("xxxxxxxx");
    } else {
        let c = s.clone();
        s.push_str(&c);
    }
    println!("big {}", s.len());
}

fn other(mut n: Local<u32>, mut r: ResMut<Other>) {
    *n += 1;
    if *n <= 25 {
        return;
    }
    if r.text.is_empty() {
        r.text.push_str("yyyyyyyy");
    } else {
        let c = r.text.clone();
        r.text.push_str(&c);
    }
    println!("other {}", r.text.len());
}

pub fn plugin(app: &mut App) {
    app.init_resource::<Other>();
    app.add_systems(Update, (big, other));
}
"#,
    )
    .unwrap();
    let mut said = logs(&mut app);
    let mut failed = Vec::new();
    for _ in 0..50 {
        app.update();
        said.extend(logs(&mut app));
        failed.extend(reports(&mut app).into_iter().filter_map(|r| match r {
            ModReport::Failed(f) => Some((f.system, f.error)),
            _ => None,
        }));
    }
    // `big` keeps 8 MiB, failing at 16 (what a call prints stays printed):
    // `other` then fails at 8 MiB, with `big`'s 8 still counted.
    let mb = |n: usize| (n << 20).to_string();
    assert!(
        said.contains(&format!("big {}", mb(16))),
        "{said:?} {failed:?}"
    );
    assert!(
        said.contains(&format!("other {}", mb(8))),
        "{said:?} {failed:?}"
    );
    assert!(!said.contains(&format!("other {}", mb(16))), "{said:?}");
    let systems: Vec<&str> = failed.iter().map(|(s, _)| s.as_str()).collect();
    assert_eq!(systems, ["big", "other"], "{failed:?}");
    assert_eq!(failed.len(), 2, "{failed:?}");
    assert!(
        failed.iter().all(|(_, e)| e.contains("16 MiB")),
        "{failed:?}"
    );
}

static RUST_COLLECTIONS: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// [`LOCAL_COLLECTIONS`]' system, in Rust.
mod rust_local_collections {
    use super::*;
    use std::cell::RefCell;
    use std::collections::{BTreeMap, HashMap, VecDeque};

    fn say(s: String) {
        RUST_COLLECTIONS.lock().unwrap().push(s);
    }

    pub fn tally(
        mut counts: Local<HashMap<String, u32>>,
        mut order: Local<VecDeque<String>>,
        cell: Local<RefCell<Vec<u32>>>,
        mut sorted: Local<BTreeMap<u32, String>>,
    ) {
        let n = counts.len() as u32;
        *counts.entry(format!("k{}", n % 3)).or_insert(0) += 1;
        counts.insert(format!("n{n}"), n);
        order.push_back(format!("o{n}"));
        if order.len() > 2 {
            order.pop_front();
        }
        cell.borrow_mut().push(n);
        sorted.insert(n, format!("s{n}"));
        let mut total = 0;
        for v in counts.values() {
            total += *v;
        }
        say(format!(
            "tally {} {total} {:?} {:?} {:?}",
            counts.len(),
            *order,
            cell.borrow(),
            sorted.last_key_value()
        ));
    }
}

const LOCAL_COLLECTIONS: &str = r#"
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, VecDeque};

fn say(s: String) {
    println!("{s}");
}

fn tally(mut counts: Local<HashMap<String, u32>>, mut order: Local<VecDeque<String>>, cell: Local<RefCell<Vec<u32>>>, mut sorted: Local<BTreeMap<u32, String>>) {
    let n = counts.len() as u32;
    *counts.entry(format!("k{}", n % 3)).or_insert(0) += 1;
    counts.insert(format!("n{n}"), n);
    order.push_back(format!("o{n}"));
    if order.len() > 2 {
        order.pop_front();
    }
    cell.borrow_mut().push(n);
    sorted.insert(n, format!("s{n}"));
    let mut total = 0;
    for v in counts.values() {
        total += *v;
    }
    say(format!("tally {} {total} {:?} {:?} {:?}", counts.len(), *order, cell.borrow(), sorted.last_key_value()));
}

pub fn plugin(app: &mut App) {
    app.add_systems(Update, tally);
}
"#;

/// `Local`s of the library's collections and of a `RefCell` (which is
/// `Send`, all a `Local` asks) are kept across frames, as in Bevy.
#[test]
fn local_collections_are_kept_as_in_bevy() {
    let mut bevy = App::new();
    bevy.add_systems(Update, rust_local_collections::tally);
    for _ in 0..5 {
        bevy.update();
    }
    let expected = RUST_COLLECTIONS.lock().unwrap().clone();
    assert_eq!(expected.len(), 5);
    let mut app = game();
    load(&mut app, LOCAL_COLLECTIONS).unwrap();
    let mut said = logs(&mut app);
    said.extend(run(&mut app, 4));
    assert_eq!(said, expected, "{:?}", reports(&mut app));
}

/// A closure system capturing collections keeps them, as a closure
/// observer does.
#[test]
fn a_closure_system_keeps_captured_collections() {
    let mut app = game();
    load(
        &mut app,
        r#"
use std::collections::{BTreeSet, BinaryHeap, HashSet};

pub fn plugin(app: &mut App) {
    let mut set: HashSet<String> = HashSet::new();
    let mut heap: BinaryHeap<u32> = BinaryHeap::new();
    let mut tree: BTreeSet<u32> = BTreeSet::new();
    app.add_systems(Update, move || {
        let n = set.len() as u32;
        set.insert(format!("s{n}"));
        heap.push(n * 7 % 5);
        tree.insert(n % 2);
        println!("{} {:?} {:?} {}", set.len(), heap.peek(), tree, set.contains("s0"));
    });
}
"#,
    )
    .unwrap();
    let mut said = logs(&mut app);
    said.extend(run(&mut app, 2));
    assert_eq!(
        said,
        [
            "1 Some(0) {0} true",
            "2 Some(2) {0, 1} true",
            "3 Some(4) {0, 1} true"
        ],
        "{:?}",
        reports(&mut app)
    );
}

static RUST_ARCS: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// [`ARC_SYSTEMS`]' plugin, in Rust.
mod rust_arc_systems {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, Ordering};

    fn say(s: String) {
        RUST_ARCS.lock().unwrap().push(s);
    }

    pub struct Loud(pub u32);

    impl Drop for Loud {
        fn drop(&mut self) {
            say(format!("drop {}", self.0));
        }
    }

    pub fn plugin(app: &mut App) {
        let shared = Arc::new(Mutex::new(Vec::<u32>::new()));
        let loud = Arc::new(Loud(3));
        let (a, l) = (shared.clone(), loud.clone());
        app.add_systems(
            Update,
            move |mut mine: Local<Option<Arc<Mutex<Vec<u32>>>>>| {
                if mine.is_none() {
                    *mine = Some(a.clone());
                }
                mine.as_ref().unwrap().lock().unwrap().push(1);
                let n = a.lock().unwrap().len();
                say(format!(
                    "first {n} {} {}",
                    Arc::strong_count(&a),
                    Arc::strong_count(&l)
                ));
            },
        );
        app.add_systems(PostUpdate, move || {
            shared.lock().unwrap().push(2);
            let all = format!("{:?}", shared.lock().unwrap());
            say(format!(
                "second {all} {} {}",
                Arc::strong_count(&shared),
                Arc::strong_count(&loud)
            ));
        });
        app.add_systems(bevy_app::Last, |count: Local<Arc<AtomicU32>>| {
            say(format!("last {}", count.fetch_add(1, Ordering::SeqCst) + 1));
        });
    }
}

const ARC_SYSTEMS: &str = r#"
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

fn say(s: String) {
    println!("{s}");
}

struct Loud(u32);

impl Drop for Loud {
    fn drop(&mut self) {
        say(format!("drop {}", self.0));
    }
}

pub fn plugin(app: &mut App) {
    let shared = Arc::new(Mutex::new(Vec::<u32>::new()));
    let loud = Arc::new(Loud(3));
    let (a, l) = (shared.clone(), loud.clone());
    app.add_systems(Update, move |mut mine: Local<Option<Arc<Mutex<Vec<u32>>>>>| {
        if mine.is_none() {
            *mine = Some(a.clone());
        }
        mine.as_ref().unwrap().lock().unwrap().push(1);
        let n = a.lock().unwrap().len();
        say(format!("first {n} {} {}", Arc::strong_count(&a), Arc::strong_count(&l)));
    });
    app.add_systems(PostUpdate, move || {
        shared.lock().unwrap().push(2);
        let all = format!("{:?}", shared.lock().unwrap());
        say(format!("second {all} {} {}", Arc::strong_count(&shared), Arc::strong_count(&loud)));
    });
    app.add_systems(Last, |count: Local<Arc<AtomicU32>>| {
        say(format!("last {}", count.fetch_add(1, Ordering::SeqCst) + 1));
    });
}
"#;

/// Closure systems capturing clones of one `Arc`, and a `Local` holding
/// another, share its value across frames as in Bevy, `Arc::strong_count`
/// counting each; the value is dropped once, as the systems go. A
/// `Local<Arc<T>>` starts from `Arc::default()`.
#[test]
fn closure_systems_and_locals_share_an_arc_as_in_bevy() {
    let mut bevy = App::new();
    rust_arc_systems::plugin(&mut bevy);
    // (The frame the mod is unloaded in runs its systems too.)
    for _ in 0..4 {
        bevy.update();
    }
    drop(bevy);
    let expected = std::mem::take(&mut *RUST_ARCS.lock().unwrap());
    assert_eq!(expected.len(), 13, "{expected:?}");
    let mut app = game();
    load(&mut app, ARC_SYSTEMS).unwrap();
    let mut said = logs(&mut app);
    said.extend(run(&mut app, 2));
    said.extend(unload(&mut app));
    assert_eq!(said, expected, "{:?}", reports(&mut app));
}

static RUST_WEAKS: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// [`WEAK_SYSTEMS`]' plugin, in Rust.
mod rust_weak_systems {
    use super::*;
    use std::sync::{Arc, Weak};

    fn say(s: String) {
        RUST_WEAKS.lock().unwrap().push(s);
    }

    pub struct Loud(pub u32);

    impl Drop for Loud {
        fn drop(&mut self) {
            say(format!("drop {}", self.0));
        }
    }

    pub fn plugin(app: &mut App) {
        let loud = Arc::new(Loud(7));
        let weak = Arc::downgrade(&loud);
        let w = weak.clone();
        let never: Weak<Loud> = Weak::new();
        let mut keep = Some(loud);
        app.add_systems(Update, move |mut frame: Local<u32>| {
            *frame += 1;
            let counts = keep
                .as_ref()
                .map(|l| (Arc::strong_count(l), Arc::weak_count(l)));
            say(format!("keep {} {counts:?}", *frame));
            if *frame == 2 {
                keep = None;
            }
        });
        app.add_systems(
            PostUpdate,
            move |mut mine: Local<Option<Weak<Loud>>>, kept: Local<Weak<Loud>>| {
                if mine.is_none() {
                    *mine = Some(w.clone());
                }
                let up = mine
                    .as_ref()
                    .unwrap()
                    .upgrade()
                    .map(|l| (l.0, Arc::strong_count(&l)));
                say(format!(
                    "up {up:?} {} {} {}",
                    weak.strong_count(),
                    weak.weak_count(),
                    kept.upgrade().is_none()
                ));
                say(format!(
                    "never {} {} {}",
                    never.upgrade().is_none(),
                    never.strong_count(),
                    never.weak_count()
                ));
            },
        );
    }
}

const WEAK_SYSTEMS: &str = r#"
use std::sync::{Arc, Weak};

fn say(s: String) {
    println!("{s}");
}

struct Loud(u32);

impl Drop for Loud {
    fn drop(&mut self) {
        say(format!("drop {}", self.0));
    }
}

pub fn plugin(app: &mut App) {
    let loud = Arc::new(Loud(7));
    let weak = Arc::downgrade(&loud);
    let w = weak.clone();
    let never: Weak<Loud> = Weak::new();
    let mut keep = Some(loud);
    app.add_systems(Update, move |mut frame: Local<u32>| {
        *frame += 1;
        let counts = keep.as_ref().map(|l| (Arc::strong_count(l), Arc::weak_count(l)));
        say(format!("keep {} {counts:?}", *frame));
        if *frame == 2 {
            keep = None;
        }
    });
    app.add_systems(PostUpdate, move |mut mine: Local<Option<Weak<Loud>>>, kept: Local<Weak<Loud>>| {
        if mine.is_none() {
            *mine = Some(w.clone());
        }
        let up = mine.as_ref().unwrap().upgrade().map(|l| (l.0, Arc::strong_count(&l)));
        say(format!("up {up:?} {} {} {}", weak.strong_count(), weak.weak_count(), kept.upgrade().is_none()));
        say(format!("never {} {} {}", never.upgrade().is_none(), never.strong_count(), never.weak_count()));
    });
}
"#;

/// Closure systems and `Local`s holding `std::sync::Weak`s of an `Arc`
/// another system holds, as in Bevy: `upgrade` gives the value while the
/// `Arc` is kept and `None` after its system drops it (its `Drop` running
/// once), `strong_count` and `weak_count` count as Rust's do, and
/// `Weak::new()` (a `Local<Weak<T>>`'s default) points to nothing.
#[test]
fn closure_systems_and_locals_hold_weaks_as_in_bevy() {
    let mut bevy = App::new();
    rust_weak_systems::plugin(&mut bevy);
    for _ in 0..4 {
        bevy.update();
    }
    drop(bevy);
    let expected = std::mem::take(&mut *RUST_WEAKS.lock().unwrap());
    assert_eq!(expected.len(), 13, "{expected:?}");
    assert!(expected.contains(&"drop 7".to_owned()), "{expected:?}");
    let mut app = game();
    load(&mut app, WEAK_SYSTEMS).unwrap();
    let mut said = logs(&mut app);
    said.extend(run(&mut app, 2));
    said.extend(unload(&mut app));
    assert_eq!(said, expected, "{:?}", reports(&mut app));
}

/// An `Arc<T>` is `Send` only when `T` is `Send + Sync`: rustc refuses
/// one of a `Cell` in a `Local` (error[E0277]).
#[test]
fn a_local_arc_of_what_isnt_sync_is_refused_as_in_rust() {
    let mut app = game();
    app.world_mut().write_message(LoadModSource {
        name: "owned.ox".to_owned(),
        source: "use std::cell::Cell;\nuse std::sync::Arc;\nfn tick(l: Local<Arc<Cell<u32>>>) { l.set(l.get() + 1); }\npub fn plugin(app: &mut App) { app.add_systems(Update, tick); }".to_owned(),
    });
    let mut said = String::new();
    for _ in 0..3 {
        app.update();
        for r in reports(&mut app) {
            said.push_str(&format!("{r:?}\n"));
        }
    }
    assert!(
        said.contains("`Cell<u32>` cannot be shared between threads safely (error[E0277] in rustc"),
        "{said}"
    );
}

/// An `Rc` isn't `Send`: rustc refuses it in a `Local` and in a closure
/// Bevy runs, as a `RefCell` (not `Sync`) in the closure (error[E0277]).
#[test]
fn locals_and_closures_holding_what_isnt_send_are_refused_as_in_rust() {
    for (source, why) in [
        (
            "use std::rc::Rc;\nfn tick(l: Local<Option<Rc<u32>>>) {}\npub fn plugin(app: &mut App) { app.add_systems(Update, tick); }",
            "takes `Local<Option<Rc<u32>>>`: `Rc<u32>` cannot be sent between threads safely (error[E0277] in rustc: `Local<T>` needs `T: Send`)",
        ),
        (
            "use std::cell::Cell;\npub fn plugin(app: &mut App) { let c = Cell::new(1u32); app.add_systems(Update, move || { c.set(c.get() + 1); }); }",
            "captures `c`, a `Cell<u32>`: `Cell<u32>` cannot be shared between threads safely (error[E0277] in rustc",
        ),
    ] {
        let mut app = game();
        app.world_mut().write_message(LoadModSource {
            name: "owned.ox".to_owned(),
            source: source.to_owned(),
        });
        let mut said = String::new();
        for _ in 0..3 {
            app.update();
            for r in reports(&mut app) {
                said.push_str(&format!("{r:?}\n"));
            }
        }
        assert!(said.contains(why), "{why}\n{said}");
    }
}

/// A `Local<T>` needs `T: Default` (Bevy's `FromWorld`): refused,
/// saying why.
#[test]
fn locals_without_default_are_refused() {
    for (source, why) in [(
        "struct NoDefault { n: u32 }\nfn tick(mut l: Local<NoDefault>) { l.n += 1; }",
        "Default",
    )] {
        let mut app = game();
        app.world_mut().write_message(LoadModSource {
            name: "owned.ox".to_owned(),
            source: format!(
                "{source}\npub fn plugin(app: &mut App) {{ app.add_systems(Update, tick); }}"
            ),
        });
        let mut said = String::new();
        for _ in 0..3 {
            app.update();
            for r in reports(&mut app) {
                said.push_str(&format!("{r:?}\n"));
            }
        }
        assert!(said.contains(why), "{said}");
    }
}

/// An observer takes `Local`s too, as in Bevy.
#[test]
fn an_observer_keeps_its_own_locals() {
    let mut app = game();
    load(
        &mut app,
        r#"
#[derive(Event)]
struct Ping { n: u32 }

fn on_ping(ping: On<Ping>, mut seen: Local<Vec<u32>>) {
    seen.push(ping.n);
    println!("{:?}", *seen);
}

fn ping(mut commands: Commands, mut n: Local<u32>) {
    *n += 1;
    commands.trigger(Ping { n: *n * 10 });
}

pub fn plugin(app: &mut App) {
    app.add_systems(Update, ping);
    app.add_observer(on_ping);
}
"#,
    )
    .unwrap();
    let mut said = logs(&mut app);
    said.extend(run(&mut app, 2));
    assert_eq!(
        said,
        ["[10]", "[10, 20]", "[10, 20, 30]"],
        "{:?}",
        reports(&mut app)
    );
}

/// An observer added twice is two observers, each with its own `Local`s,
/// as in Bevy (which prints `1 1 2 2` for two triggers).
#[test]
fn an_observer_added_twice_runs_twice_with_locals_of_its_own() {
    #[derive(Event)]
    struct Ping;
    fn on_ping(_ping: On<Ping>, mut n: Local<u32>) {
        *n += 1;
        RUST_TWICE.lock().unwrap().push(n.to_string());
    }
    static RUST_TWICE: Mutex<Vec<String>> = Mutex::new(Vec::new());
    let mut bevy = App::new();
    bevy.add_observer(on_ping).add_observer(on_ping);
    bevy.world_mut().trigger(Ping);
    bevy.world_mut().trigger(Ping);
    let expected = RUST_TWICE.lock().unwrap().clone();
    assert_eq!(expected, ["1", "1", "2", "2"]);

    let mut app = game();
    load(
        &mut app,
        r#"
#[derive(Event)]
struct Ping;

fn on_ping(_ping: On<Ping>, mut n: Local<u32>) {
    *n += 1;
    println!("{}", *n);
}

fn ping(mut commands: Commands, mut sent: Local<u32>) {
    if *sent < 2 {
        *sent += 1;
        commands.trigger(Ping);
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Update, ping);
    app.add_observer(on_ping);
    app.add_observer(on_ping);
}
"#,
    )
    .unwrap();
    let mut said = logs(&mut app);
    said.extend(run(&mut app, 2));
    assert_eq!(said, expected, "{:?}", reports(&mut app));
}

/// A `Local` whose first value doesn't fit in the room left under the
/// cap fails its system's first call, reported once: the system is then
/// disabled (as every failure policy does), so it isn't tried again.
#[test]
fn a_local_too_big_to_start_fails_once() {
    let mut app = game();
    app.insert_resource(ModFailurePolicy::Always(FailureAction::DisableSystem));
    app.world_mut().write_message(LoadModSource {
        name: "owned.ox".to_owned(),
        source: r#"
struct Big { v: Vec<u8> }
impl Default for Big {
    fn default() -> Big { Big { v: vec![1; 17 << 20] } }
}

fn big(b: Local<Big>) {
    println!("big {}", b.v.len());
}

fn tick(mut n: Local<u32>) {
    *n += 1;
    println!("tick {}", *n);
}

pub fn plugin(app: &mut App) { app.add_systems(Update, (big, tick)); }
"#
        .to_owned(),
    });
    let mut said = Vec::new();
    let mut failed = Vec::new();
    for _ in 0..6 {
        app.update();
        said.extend(logs(&mut app));
        failed.extend(reports(&mut app).into_iter().filter_map(|r| match r {
            ModReport::Failed(f) => Some((f.system, f.error)),
            _ => None,
        }));
    }
    assert!(!said.iter().any(|l| l.starts_with("big")), "{said:?}");
    assert!(said.contains(&"tick 3".to_owned()), "{said:?}");
    assert_eq!(failed.len(), 1, "{failed:?}");
    assert_eq!(failed[0].0, "big", "{failed:?}");
    assert!(failed[0].1.contains("16 MiB"), "{failed:?}");
}

static RUST_NAMES: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Components owning memory, as Rust and Bevy run them.
mod rust_names {
    use super::*;

    #[derive(Component)]
    pub struct Name(String);

    #[derive(Component)]
    pub struct Seen {
        ids: Vec<u32>,
        tag: Option<String>,
        notes: Vec<String>,
    }

    pub fn setup(mut commands: Commands) {
        commands.spawn((
            Name(String::from("a")),
            Seen {
                ids: vec![1],
                tag: None,
                notes: Vec::new(),
            },
        ));
        commands.spawn((
            Name(String::from("b")),
            Seen {
                ids: Vec::new(),
                tag: Some(String::from("t")),
                notes: vec![String::from("n")],
            },
        ));
    }

    pub fn grow(mut q: Query<(&mut Name, &mut Seen)>) {
        for (mut name, mut seen) in &mut q {
            name.0.push('+');
            let n = seen.ids.len() as u32;
            seen.ids.push(n * 10);
            if let Some(t) = &mut seen.tag {
                t.push('!');
            }
            let note = format!("{}{}", name.0, n);
            seen.notes.push(note);
        }
    }

    pub fn show(q: Query<(&Name, &Seen)>) {
        for (name, seen) in &q {
            RUST_NAMES.lock().unwrap().push(format!(
                "{} {:?} {:?} {:?}",
                name.0, seen.ids, seen.tag, seen.notes
            ));
        }
    }
}

const NAMES: &str = r#"
#[derive(Component)]
struct Name(String);

#[derive(Component)]
struct Seen { ids: Vec<u32>, tag: Option<String>, notes: Vec<String> }

fn setup(mut commands: Commands) {
    commands.spawn((Name(String::from("a")), Seen { ids: vec![1], tag: None, notes: Vec::new() }));
    commands.spawn((Name(String::from("b")), Seen { ids: Vec::new(), tag: Some(String::from("t")), notes: vec![String::from("n")] }));
}

fn grow(mut q: Query<(&mut Name, &mut Seen)>) {
    for (mut name, mut seen) in &mut q {
        name.0.push('+');
        let n = seen.ids.len() as u32;
        seen.ids.push(n * 10);
        if let Some(t) = &mut seen.tag {
            t.push('!');
        }
        let note = format!("{}{}", name.0, n);
        seen.notes.push(note);
    }
}

fn show(q: Query<(&Name, &Seen)>) {
    for (name, seen) in &q {
        println!("{} {:?} {:?} {:?}", name.0, seen.ids, seen.tag, seen.notes);
    }
}
"#;

/// A mod's own components holding `String`s, `Vec`s (of `String`s too)
/// and `Option<String>`: each entity's kept apart, what a system changes
/// kept from frame to frame, as in Bevy.
#[test]
fn components_keep_strings_and_vecs_across_frames_as_in_bevy() {
    let mut bevy = App::new();
    bevy.add_systems(bevy_app::Startup, rust_names::setup)
        .add_systems(Update, (rust_names::grow, rust_names::show).chain());
    for _ in 0..3 {
        bevy.update();
    }
    let expected = RUST_NAMES.lock().unwrap().clone();
    assert_eq!(expected.len(), 6, "{expected:?}");
    assert_eq!(
        expected[4],
        r#"a+++ [1, 10, 20, 30] None ["a+1", "a++2", "a+++3"]"#
    );

    let mut app = game();
    load(
        &mut app,
        &format!(
            "{NAMES}\npub fn plugin(app: &mut App) {{ app.add_systems(Startup, setup); app.add_systems(Update, (grow, show).chain()); }}"
        ),
    )
    .unwrap();
    let mut said = logs(&mut app);
    said.extend(run(&mut app, 2));
    assert_eq!(said, expected, "{:?}", reports(&mut app));
}

/// A reload with the same types keeps what the components hold, as it
/// keeps other components' fields.
#[test]
fn a_reload_keeps_components_owning_memory() {
    let mut app = game();
    let source = |version: &str| {
        format!(
            "{NAMES}\nfn tell() {{ println!(\"{version}\"); }}\npub fn plugin(app: &mut App) {{ app.add_systems(Startup, setup); app.add_systems(Update, (tell, grow, show).chain()); }}"
        )
    };
    load(&mut app, &source("one")).unwrap();
    let mut said = logs(&mut app);
    said.extend(run(&mut app, 1));
    assert_eq!(
        said.last().unwrap(),
        r#"b++ [0, 10] Some("t!!") ["n", "b+0", "b++1"]"#
    );
    load(&mut app, &source("two")).unwrap();
    let mut said = logs(&mut app);
    said.extend(run(&mut app, 1));
    // (The first version's entities, carried over, among the lines.)
    assert!(
        said.contains(
            &r#"a++++ [1, 10, 20, 30, 40] None ["a+1", "a++2", "a+++3", "a++++4"]"#.to_owned()
        ),
        "{said:?}"
    );
    assert!(said.contains(&"two".to_owned()), "{said:?}");
}

/// What a despawned entity's components owned stops counting against the
/// mod's room: a mod spawning and despawning 1 MiB a frame runs on.
#[test]
fn despawned_components_free_their_room() {
    let (said, failed) = load_and_run(
        &mut game(),
        r#"
#[derive(Component)]
struct Blob(Vec<u8>);

fn churn(mut commands: Commands, q: Query<(Entity, &Blob)>) {
    for (e, b) in &q {
        println!("{}", b.0.len());
        commands.entity(e).despawn();
    }
    commands.spawn(Blob(vec![0; 1 << 20]));
}

pub fn plugin(app: &mut App) { app.add_systems(Update, churn); }
"#,
        40,
    );
    assert!(failed.is_empty(), "{failed:?}");
    assert!(said.len() >= 40, "{}", said.len());
    assert!(said.iter().all(|l| l == "1048576"), "{said:?}");
}

/// Spawning past the mod's room fails that call, with the cap's message;
/// the mod's other systems run on, and what it changes in place counts
/// too.
#[test]
fn components_owning_more_than_the_room_fail_the_call() {
    let mut app = game();
    app.insert_resource(ModFailurePolicy::Always(FailureAction::DisableSystem));
    load(
        &mut app,
        r#"
#[derive(Component)]
struct Blob(Vec<u8>);

fn pile(mut commands: Commands) {
    commands.spawn(Blob(vec![0; 5 << 20]));
}

fn count(q: Query<&Blob>) {
    let mut n = 0;
    for b in &q {
        n += b.0.len() >> 20;
    }
    println!("{n}");
}

pub fn plugin(app: &mut App) { app.add_systems(Update, (pile, count).chain()); }
"#,
    )
    .unwrap();
    let mut said = logs(&mut app);
    let mut failed = Vec::new();
    for _ in 0..6 {
        // (`load` dropped the first frame's reports.)
        app.update();
        said.extend(logs(&mut app));
        failed.extend(reports(&mut app).into_iter().filter_map(|r| match r {
            ModReport::Failed(f) => Some((f.system, f.error)),
            _ => None,
        }));
    }
    // Three fit in 16 MiB, a fourth doesn't.
    assert_eq!(
        said.last().map(String::as_str),
        Some("15"),
        "{said:?} {failed:?}"
    );
    assert!(said.len() >= 6, "{said:?}");
    assert_eq!(failed.len(), 1, "{failed:?}");
    assert!(
        failed.iter().all(|(system, e)| system == "pile"
            && e.contains("16 MiB")
            && e.contains("components")),
        "{failed:?}"
    );
}

/// Systems of one mod running in one frame share the room: what each
/// call spawns is reserved when it returns, before any applies, so two
/// spawning 10 MiB each in one frame can't both have it, and the count
/// never passes the cap.
#[test]
fn systems_spawning_in_one_frame_share_the_room() {
    let (said, failed) = load_and_run(
        &mut game(),
        r#"
#[derive(Component)]
struct Blob(Vec<u8>);

fn one(mut commands: Commands) { commands.spawn(Blob(vec![0; 10 << 20])); }

fn two(mut commands: Commands) { commands.spawn(Blob(vec![0; 10 << 20])); }

fn count(q: Query<&Blob>) {
    let mut n = 0;
    for b in &q {
        n += b.0.len() >> 20;
    }
    println!("{n}");
}

pub fn plugin(app: &mut App) {
    app.add_systems(Update, (one, two));
    app.add_systems(PostUpdate, count);
}
"#,
        4,
    );
    // The first frame: one of them spawns, the other is refused; the next,
    // the one left is refused too.
    assert!(said.len() >= 3, "{said:?}");
    assert!(said.iter().all(|l| l == "10"), "{said:?} {failed:?}");
    assert_eq!(failed.len(), 2, "{failed:?}");
    assert!(
        failed
            .iter()
            .all(|e| e.contains("16 MiB") && e.contains("components")),
        "{failed:?}"
    );
}

/// Inserting over a value, or the game removing it, frees what the old
/// one took: a mod doing either each frame runs on.
#[test]
fn replaced_and_removed_components_free_their_room() {
    /// Marks what the game strips each frame.
    #[derive(Component, bevy_reflect::Reflect, Default)]
    #[reflect(Component)]
    struct Doomed;
    let mut app = App::new();
    app.add_plugins((
        TaskPoolPlugin::default(),
        AssetPlugin::default(),
        OxeonPlugin::default(),
    ))
    .register_type::<Doomed>()
    .expose_to_mods::<Doomed>()
    .add_systems(
        PostUpdate,
        |mut commands: Commands, q: Query<Entity, With<Doomed>>| {
            for e in &q {
                commands.entity(e).retain::<Doomed>();
            }
        },
    );
    app.finish();
    app.cleanup();
    let (said, failed) = load_and_run(
        &mut app,
        r#"
#[derive(Component)]
struct Kept(Vec<u8>);

#[derive(Component)]
struct Gone(Vec<u8>);

fn setup(mut commands: Commands) { commands.spawn(Kept(Vec::new())); }

fn churn(mut commands: Commands, q: Query<(Entity, &Kept)>) {
    for (e, k) in &q {
        println!("{}", k.0.len());
        // Over the value it holds: 4 MiB each time.
        commands.entity(e).insert(Kept(vec![1; 4 << 20]));
    }
    // Removed by the game after this frame: 4 MiB each time.
    commands.spawn((Gone(vec![2; 4 << 20]), Doomed));
}

pub fn plugin(app: &mut App) { app.add_systems(Startup, setup); app.add_systems(Update, churn); }
"#,
        20,
    );
    assert!(failed.is_empty(), "{failed:?}");
    assert!(said.len() >= 20, "{}", said.len());
    assert!(said.iter().skip(1).all(|l| l == "4194304"), "{said:?}");
}

/// A reload that changes the layout of a component owning memory removes
/// the old values (they aren't moved to the new layout yet), and what
/// they took stops counting.
#[test]
fn a_reload_changing_an_owning_components_layout_removes_its_values() {
    let mut app = game();
    app.insert_resource(ModFailurePolicy::Always(FailureAction::DisableSystem));
    let source = |fields: &str, value: &str| {
        format!(
            r#"
#[derive(Component)]
struct Blob({fields});

fn pile(mut commands: Commands, q: Query<&Blob>) {{
    let mut n = 0;
    for _ in &q {{
        n += 1;
    }}
    println!("{{n}}");
    if n == 0 {{
        commands.spawn(Blob({value}));
    }}
}}

pub fn plugin(app: &mut App) {{ app.add_systems(Update, pile); }}
"#
        )
    };
    load(&mut app, &source("Vec<u8>", "vec![0; 12 << 20]")).unwrap();
    run(&mut app, 2);
    load(&mut app, &source("Vec<u8>, u32", "vec![0; 12 << 20], 1")).unwrap();
    let mut said = logs(&mut app);
    said.extend(run(&mut app, 3));
    let failed: Vec<_> = reports(&mut app)
        .into_iter()
        .filter_map(|r| match r {
            ModReport::Failed(f) => Some(f.error),
            _ => None,
        })
        .collect();
    // The old value went: the new version finds none, and its 12 MiB fit.
    assert!(said.contains(&"0".to_owned()), "{said:?}");
    assert_eq!(said.last().map(String::as_str), Some("1"), "{said:?}");
    assert!(failed.is_empty(), "{failed:?}");
}

/// Growing a component in place past the room fails the call too, and
/// keeps the value it had.
#[test]
fn a_component_growing_past_the_room_fails_the_call() {
    let (said, failed) = load_and_run(
        &mut game(),
        r#"
#[derive(Component)]
struct Text(String);

fn setup(mut commands: Commands) { commands.spawn(Text(String::from("x"))); }

fn double(mut q: Query<&mut Text>) {
    for mut t in &mut q {
        let c = t.0.clone();
        t.0.push_str(&c);
        println!("{}", t.0.len());
    }
}

pub fn plugin(app: &mut App) { app.add_systems(Startup, setup); app.add_systems(Update, double); }
"#,
        30,
    );
    assert!(failed.iter().any(|e| e.contains("16 MiB")), "{failed:?}");
    assert!(said.contains(&"8388608".to_owned()), "{said:?}");
    assert!(!said.contains(&"33554432".to_owned()), "{said:?}");
}

#[test]
fn a_component_owning_memory_with_a_drop_impl_is_refused() {
    let mut app = game();
    let error = load(
        &mut app,
        r#"
#[derive(Component)]
struct Notes { lines: Vec<String> }

impl Drop for Notes {
    fn drop(&mut self) { println!("dropped"); }
}

fn show(q: Query<&Notes>) { for n in &q { println!("{}", n.lines.len()); } }

pub fn plugin(app: &mut App) { app.add_systems(Update, show); }
"#,
    )
    .unwrap_err();
    assert!(
        error.contains("`Notes` holds a `String` or a `Vec` and has an `impl Drop`"),
        "{error}"
    );
}

/// A mod's resource and component owning memory, for saving and
/// reflection: the mod prints them each frame.
const BOOK: &str = r#"
#[derive(Resource)]
struct Book { title: String, pages: Vec<u32>, note: Option<String> }

#[derive(Component)]
struct Tag { name: String, words: Vec<String> }

fn spawn(mut commands: Commands) {
    commands.spawn(Tag { name: String::from("hero"), words: vec![String::from("brave"), String::from("bold")] });
}

fn show(b: Res<Book>, q: Query<&Tag>) {
    println!("book {} {:?} {:?}", b.title, b.pages, b.note);
    for t in &q { println!("tag {} {:?}", t.name, t.words); }
}

pub fn plugin(app: &mut App) {
    app.insert_resource(Book { title: String::from("Dune"), pages: vec![1, 2, 3], note: Some(String::from("sand")) });
    app.add_systems(Startup, spawn);
    app.add_systems(Update, show);
}
"#;

/// The mod's type `path` (`Book`, `Tag`).
fn mod_type(app: &App, path: &str) -> oxeon::reflect::ModType {
    app.world()
        .resource::<oxeon::reflect::ModTypes>()
        .get("owned.ox", path)
        .unwrap_or_else(|| panic!("no `{path}`"))
        .clone()
}

/// The entity holding the mod's `Tag`.
fn tagged(app: &mut App) -> Entity {
    let id = mod_type(app, "Tag").component.unwrap();
    let world = app.world_mut();
    let mut q = world.query::<bevy_ecs::world::EntityRef>();
    q.iter(world)
        .find(|e| e.contains_id(id))
        .map(|e| e.id())
        .expect("a tagged entity")
}

/// The last `book ..` and `tag ..` lines the mod printed in `frames`.
fn book_and_tag(app: &mut App, frames: usize) -> (String, String) {
    let said = run(app, frames);
    let last = |p: &str| {
        said.iter()
            .rev()
            .find(|l| l.starts_with(p))
            .cloned()
            .unwrap_or_else(|| panic!("no {p:?} in {said:?}"))
    };
    (last("book "), last("tag "))
}

#[test]
fn resources_and_components_owning_memory_are_saved_and_loaded() {
    use oxeon::save::{SavedMods, load_mods, save_mods};
    let mut first = game();
    load(&mut first, BOOK).unwrap();
    run(&mut first, 2);
    let saved = save_mods(first.world_mut()).unwrap();
    let json = serde_json::to_string(&saved).unwrap();
    assert!(
        json.contains("\"Dune\"") && json.contains("\"bold\""),
        "{json}"
    );

    // Another session, whose plugin starts elsewhere and spawns nothing.
    let mut second = game();
    let other = BOOK
        .replace(
            r#"Book { title: String::from("Dune"), pages: vec![1, 2, 3], note: Some(String::from("sand")) }"#,
            r#"Book { title: String::new(), pages: Vec::new(), note: None }"#,
        )
        .replace("fn spawn(mut commands: Commands) {", "fn spawn(mut commands: Commands) { return;");
    load(&mut second, &other).unwrap();
    run(&mut second, 1);
    let saved: SavedMods = serde_json::from_str(&json).unwrap();
    let report = load_mods(
        second.world_mut(),
        &saved,
        &mut std::collections::HashMap::new(),
    );
    assert!(report.is_clean(), "{report:?}");
    assert_eq!(
        book_and_tag(&mut second, 2),
        (
            r#"book Dune [1, 2, 3] Some("sand")"#.to_owned(),
            r#"tag hero ["brave", "bold"]"#.to_owned()
        )
    );
    // Saved again, the same (but for the entity's id in this world).
    let again: SavedMods = serde_json::from_str(
        &serde_json::to_string(&save_mods(second.world_mut()).unwrap()).unwrap(),
    )
    .unwrap();
    assert_eq!(again.resources, saved.resources);
    assert_eq!(again.entities.len(), 1);
    assert_eq!(again.entities[0].components, saved.entities[0].components);
}

#[test]
fn reflected_edits_of_values_owning_memory_reach_the_mod() {
    use bevy_reflect::list::DynamicList;
    use bevy_reflect::structs::DynamicStruct;
    let mut app = game();
    load(&mut app, BOOK).unwrap();
    run(&mut app, 2);
    let (book, tag) = (mod_type(&app, "Book"), mod_type(&app, "Tag"));
    let entity = tagged(&mut app);

    // Read as their real types.
    let value = tag.reflect(app.world(), entity).unwrap().expect("the tag");
    let bevy_reflect::ReflectRef::Struct(s) = value.reflect_ref() else {
        panic!("{value:?}")
    };
    assert_eq!(
        s.field("name").unwrap().try_downcast_ref::<String>(),
        Some(&"hero".to_owned())
    );
    let bevy_reflect::ReflectRef::List(words) = s.field("words").unwrap().reflect_ref() else {
        panic!("{value:?}")
    };
    assert_eq!(
        words.get(1).unwrap().try_downcast_ref::<String>(),
        Some(&"bold".to_owned())
    );

    // A `String` field and a `Vec`'s element, as an inspector edits them.
    let mut edited = value;
    {
        let bevy_reflect::ReflectMut::Struct(s) = edited.reflect_mut() else {
            panic!()
        };
        s.field_mut("name").unwrap().apply(&"villain".to_owned());
        let bevy_reflect::ReflectMut::List(words) = s.field_mut("words").unwrap().reflect_mut()
        else {
            panic!()
        };
        words.get_mut(1).unwrap().apply(&"sly".to_owned());
        words.push(Box::new("grim".to_owned()));
    }
    tag.apply(app.world_mut(), entity, edited.as_ref()).unwrap();
    let mut patch = DynamicStruct::default();
    let mut pages = DynamicList::default();
    pages.push(7u32);
    patch.insert("pages", pages);
    patch.insert("title", "Emma".to_owned());
    book.apply_resource(app.world_mut(), &patch).unwrap();
    assert_eq!(
        book_and_tag(&mut app, 1),
        (
            r#"book Emma [7] Some("sand")"#.to_owned(),
            r#"tag villain ["brave", "sly", "grim"]"#.to_owned()
        )
    );
    let value = book.reflect_resource(app.world()).unwrap().unwrap();
    let bevy_reflect::ReflectRef::Struct(s) = value.reflect_ref() else {
        panic!("{value:?}")
    };
    let bevy_reflect::ReflectRef::Enum(note) = s.field("note").unwrap().reflect_ref() else {
        panic!("{value:?}")
    };
    assert_eq!(note.variant_name(), "Some");
    assert_eq!(
        note.field_at(0).unwrap().try_downcast_ref::<String>(),
        Some(&"sand".to_owned())
    );
}

#[test]
fn reflected_edits_past_the_cap_or_of_the_wrong_type_are_refused() {
    use bevy_reflect::list::DynamicList;
    use bevy_reflect::structs::DynamicStruct;
    let mut app = game();
    load(&mut app, BOOK).unwrap();
    run(&mut app, 2);
    let (book, tag) = (mod_type(&app, "Book"), mod_type(&app, "Tag"));
    let entity = tagged(&mut app);
    let before = book_and_tag(&mut app, 1);

    // More than the mod's 16 MiB.
    let mut big = DynamicStruct::default();
    big.insert("title", "x".repeat(17 << 20));
    let e = book.apply_resource(app.world_mut(), &big).unwrap_err();
    assert!(e.contains("16 MiB"), "{e}");
    let mut big = DynamicStruct::default();
    big.insert("name", "x".repeat(17 << 20));
    let e = tag.apply(app.world_mut(), entity, &big).unwrap_err();
    assert!(e.contains("16 MiB"), "{e}");
    // Two of 9 MiB: each fits alone, not together.
    let mut half = DynamicStruct::default();
    half.insert("title", "x".repeat(9 << 20));
    book.apply_resource(app.world_mut(), &half).unwrap();
    let mut half = DynamicStruct::default();
    half.insert("name", "y".repeat(9 << 20));
    let e = tag.apply(app.world_mut(), entity, &half).unwrap_err();
    assert!(e.contains("16 MiB"), "{e}");
    let mut back = DynamicStruct::default();
    back.insert("title", "Dune".to_owned());
    book.apply_resource(app.world_mut(), &back).unwrap();

    // Values of the wrong type.
    let mut wrong = DynamicStruct::default();
    wrong.insert("title", 5i32);
    let e = book.apply_resource(app.world_mut(), &wrong).unwrap_err();
    assert!(e.contains("`String`"), "{e}");
    let mut wrong = DynamicStruct::default();
    let mut pages = DynamicList::default();
    pages.push("seven".to_owned());
    wrong.insert("pages", pages);
    let e = book.apply_resource(app.world_mut(), &wrong).unwrap_err();
    assert!(e.contains("u32"), "{e}");
    let mut wrong = DynamicStruct::default();
    wrong.insert("words", 3u8);
    let e = tag.apply(app.world_mut(), entity, &wrong).unwrap_err();
    assert!(e.contains("Vec<String>"), "{e}");

    // Saved data of the wrong type: reported, the value kept.
    use oxeon::save::{SavedComponent, SavedMods, SavedValue, load_mods};
    let saved = SavedMods {
        entities: Vec::new(),
        resources: vec![SavedComponent {
            mod_path: "owned.ox".to_owned(),
            path: "Book".to_owned(),
            value: SavedValue::Struct(
                [
                    ("title".to_owned(), SavedValue::Int(3)),
                    (
                        "pages".to_owned(),
                        SavedValue::List(vec![SavedValue::Str("x".to_owned())]),
                    ),
                    ("note".to_owned(), SavedValue::Struct(Default::default())),
                ]
                .into(),
            ),
            layout: None,
        }],
    };
    let report = load_mods(
        app.world_mut(),
        &saved,
        &mut std::collections::HashMap::new(),
    );
    assert!(
        report.mismatched.iter().any(|m| m == "Book.title")
            && report.mismatched.iter().any(|m| m == "Book.pages.0"),
        "{report:?}"
    );
    assert_eq!(book_and_tag(&mut app, 1), before);
}

/// A mod's resource with `Vec`s of empty values (of a unit struct: a
/// `Vec<()>` field can't cross to the game), a `char` beside a one-letter
/// `String`, and a `Vec` of structs owning memory.
const SHELF: &str = r#"
struct Mark;

struct Entry { name: String, tags: Vec<u8> }

#[derive(Resource)]
struct Shelf { units: Vec<Mark>, marks: Vec<Mark>, letter: char, entries: Vec<Entry>, short: String }

fn show(s: Res<Shelf>) {
    let mut line = format!("shelf {} {} {} {:?}", s.units.len(), s.marks.len(), s.letter, s.short);
    for e in &s.entries { line = format!("{line} {}={:?}", e.name, e.tags); }
    println!("{line}");
}

fn filled() -> Shelf {
    let mut units = Vec::new();
    let mut marks = Vec::new();
    for _ in 0..1000 { units.push(Mark); marks.push(Mark); }
    let entries = vec![
        Entry { name: String::from("a"), tags: vec![1, 2] },
        Entry { name: String::from("bee"), tags: Vec::new() },
    ];
    Shelf { units, marks, letter: 'z', short: String::from("q"), entries }
}

pub fn plugin(app: &mut App) {
    app.insert_resource(filled());
    app.add_systems(Update, show);
}
"#;

const SHELF_LINE: &str = r#"shelf 1000 1000 z "q" a=[1, 2] bee=[]"#;

/// [`SHELF`], starting empty.
fn empty_shelf() -> String {
    SHELF.replace(
        "app.insert_resource(filled());",
        "app.insert_resource(Shelf { units: Vec::new(), marks: Vec::new(), letter: 'a', short: String::new(), entries: Vec::new() });",
    )
}

/// The last `shelf ..` line the mod printed in `frames`.
fn shelf(app: &mut App, frames: usize) -> String {
    let said = run(app, frames);
    said.iter()
        .rev()
        .find(|l| l.starts_with("shelf "))
        .cloned()
        .unwrap_or_else(|| panic!("no shelf in {said:?}"))
}

#[test]
fn empty_values_chars_and_owning_elements_round_trip() {
    use oxeon::save::{SavedMods, load_mods, save_mods};
    let mut first = game();
    load(&mut first, SHELF).unwrap();
    assert_eq!(shelf(&mut first, 2), SHELF_LINE);
    let shelf_type = mod_type(&first, "Shelf");

    // Read and written back as an inspector would, twice: the same value,
    // counted the same.
    let counted = oxeon::reflect::kept_bytes(first.world(), "owned.ox");
    assert!(counted > 0);
    let value = shelf_type
        .reflect_resource(first.world())
        .unwrap()
        .expect("the shelf");
    let bevy_reflect::ReflectRef::Struct(s) = value.reflect_ref() else {
        panic!("{value:?}")
    };
    let bevy_reflect::ReflectRef::List(units) = s.field("units").unwrap().reflect_ref() else {
        panic!("{value:?}")
    };
    assert_eq!(units.len(), 1000);
    for _ in 0..2 {
        shelf_type
            .apply_resource(first.world_mut(), value.as_ref())
            .unwrap();
        assert_eq!(
            oxeon::reflect::kept_bytes(first.world(), "owned.ox"),
            counted
        );
    }
    assert_eq!(shelf(&mut first, 1), SHELF_LINE);

    // Saved, through JSON (where a `char` and a one-letter `String` look
    // alike), and loaded into another session.
    let json = serde_json::to_string(&save_mods(first.world_mut()).unwrap()).unwrap();
    let mut second = game();
    load(&mut second, &empty_shelf()).unwrap();
    run(&mut second, 1);
    let saved: SavedMods = serde_json::from_str(&json).unwrap();
    let report = load_mods(
        second.world_mut(),
        &saved,
        &mut std::collections::HashMap::new(),
    );
    assert!(report.is_clean(), "{report:?}");
    assert_eq!(shelf(&mut second, 1), SHELF_LINE);
    assert_eq!(
        oxeon::reflect::kept_bytes(second.world(), "owned.ox"),
        counted
    );
}

#[test]
fn saves_and_edits_past_the_cap_change_nothing() {
    use bevy_reflect::list::DynamicList;
    use bevy_reflect::structs::DynamicStruct;
    use oxeon::save::{SavedComponent, SavedMods, SavedValue, load_mods};
    let mut app = game();
    load(&mut app, SHELF).unwrap();
    assert_eq!(shelf(&mut app, 2), SHELF_LINE);
    let shelf_type = mod_type(&app, "Shelf");
    let counted = oxeon::reflect::kept_bytes(app.world(), "owned.ox");
    let unchanged = |app: &mut App| {
        assert_eq!(oxeon::reflect::kept_bytes(app.world(), "owned.ox"), counted);
        assert_eq!(shelf(app, 1), SHELF_LINE);
    };
    let load_field = |app: &mut App, name: &str, value: SavedValue| {
        let saved = SavedMods {
            entities: Vec::new(),
            resources: vec![SavedComponent {
                mod_path: "owned.ox".to_owned(),
                path: "Shelf".to_owned(),
                value: SavedValue::Struct([(name.to_owned(), value)].into()),
                layout: None,
            }],
        };
        load_mods(
            app.world_mut(),
            &saved,
            &mut std::collections::HashMap::new(),
        )
    };

    // A saved `String` past the mod's 16 MiB.
    let report = load_field(&mut app, "short", SavedValue::Str("x".repeat(17 << 20)));
    assert!(
        report.mismatched.iter().any(|m| m.contains("16 MiB")),
        "{report:?}"
    );
    unchanged(&mut app);

    // A `Vec` of empty values longer than the cap bounds, though its
    // elements take no bytes: refused before any is read.
    let many = || SavedValue::List(vec![SavedValue::Struct(Default::default()); (1 << 20) + 1]);
    for field in ["units", "marks"] {
        let report = load_field(&mut app, field, many());
        assert!(
            report.mismatched.iter().any(|m| m.contains("16 MiB")),
            "{field}: {report:?}"
        );
        unchanged(&mut app);
    }
    let mut list = DynamicList::default();
    for _ in 0..(1 << 20) + 1 {
        list.push(());
    }
    let mut patch = DynamicStruct::default();
    patch.insert("units", list);
    let e = shelf_type
        .apply_resource(app.world_mut(), &patch)
        .unwrap_err();
    assert!(e.contains("16 MiB"), "{e}");
    unchanged(&mut app);

    // A refused reflected edit.
    let mut big = DynamicStruct::default();
    big.insert("short", "x".repeat(17 << 20));
    shelf_type
        .apply_resource(app.world_mut(), &big)
        .unwrap_err();
    unchanged(&mut app);

    // A `Vec` left as it was for an element of the wrong type gives back
    // what its other elements took: 9 MiB there and 9 MiB in another
    // field fit, as only the latter is kept.
    let entry = |name: SavedValue, tags: SavedValue| {
        SavedValue::Struct([("name".to_owned(), name), ("tags".to_owned(), tags)].into())
    };
    let saved = SavedMods {
        entities: Vec::new(),
        resources: vec![SavedComponent {
            mod_path: "owned.ox".to_owned(),
            path: "Shelf".to_owned(),
            value: SavedValue::Struct(
                [
                    (
                        "entries".to_owned(),
                        SavedValue::List(vec![
                            entry(
                                SavedValue::Str("x".repeat(9 << 20)),
                                SavedValue::List(vec![]),
                            ),
                            entry(SavedValue::Str("b".to_owned()), SavedValue::Int(3)),
                        ]),
                    ),
                    ("short".to_owned(), SavedValue::Str("y".repeat(9 << 20))),
                ]
                .into(),
            ),
            layout: None,
        }],
    };
    let report = load_mods(
        app.world_mut(),
        &saved,
        &mut std::collections::HashMap::new(),
    );
    assert_eq!(report.mismatched, ["Shelf.entries.1.tags"], "{report:?}");
    let now = oxeon::reflect::kept_bytes(app.world(), "owned.ox");
    assert!(now > 9 << 20 && now < 10 << 20, "{now}");
}

#[test]
fn a_stale_mod_type_after_unload_is_an_error() {
    use bevy_reflect::structs::DynamicStruct;
    let mut app = game();
    load(&mut app, BOOK).unwrap();
    run(&mut app, 2);
    let (book, tag) = (mod_type(&app, "Book"), mod_type(&app, "Tag"));
    let entity = tagged(&mut app);
    app.world_mut().write_message(UnloadMod {
        name: "owned.ox".to_owned(),
    });
    run(&mut app, 2);
    let mut patch = DynamicStruct::default();
    patch.insert("title", "Emma".to_owned());
    assert!(book.apply_resource(app.world_mut(), &patch).is_err());
    let mut patch = DynamicStruct::default();
    patch.insert("name", "villain".to_owned());
    assert!(tag.apply(app.world_mut(), entity, &patch).is_err());
    assert!(book.reflect_resource(app.world()).unwrap().is_none());
}

/// Unloads the mod `owned.ox` and runs the frame it goes in: what it
/// logged (its drops).
fn unload(app: &mut App) -> Vec<String> {
    app.world_mut().write_message(UnloadMod {
        name: "owned.ox".to_owned(),
    });
    run(app, 3)
}

const LOCAL_DROP: &str = r#"
#[derive(Default)]
struct Counter { n: u32 }
impl Drop for Counter {
    fn drop(&mut self) { println!("dropped at {}", self.n); }
}

fn tick(mut c: Local<Counter>) {
    c.n += 1;
    println!("tick {}", c.n);
}

pub fn plugin(app: &mut App) { app.add_systems(Update, tick); }
"#;

/// A `Local<T>` whose `T` has an `impl Drop` is dropped in the mod when
/// its system goes, as Bevy drops a system's state: on a reload (before
/// the new version's systems run, which start a new one) and on unload.
#[test]
fn a_local_with_drop_is_dropped_on_reload_and_unload() {
    let mut app = game();
    load(&mut app, LOCAL_DROP).unwrap();
    let mut said = logs(&mut app);
    said.extend(run(&mut app, 2));
    assert_eq!(
        said,
        ["tick 1", "tick 2", "tick 3"],
        "{:?}",
        reports(&mut app)
    );
    load(&mut app, &format!("{LOCAL_DROP}\n// changed")).unwrap();
    let mut said = logs(&mut app);
    said.extend(run(&mut app, 1));
    // (The old version ran in the frame the new one loaded in.)
    assert_eq!(said, ["tick 4", "dropped at 4", "tick 1", "tick 2"]);
    // (It runs once more in the frame it's unloaded in.)
    assert_eq!(unload(&mut app), ["tick 3", "dropped at 3"]);
    assert_eq!(run(&mut app, 2), Vec::<String>::new());
}

/// A closure system capturing a value whose type has an `impl Drop`:
/// the value is dropped in the mod when the system goes, as a `Local` is.
#[test]
fn a_closure_capturing_a_drop_value_drops_it_on_reload_and_unload() {
    let source = r#"
struct Loud { n: u32 }
impl Drop for Loud {
    fn drop(&mut self) { println!("dropped at {}", self.n); }
}

pub fn plugin(app: &mut App) {
    let mut loud = Loud { n: 10 };
    app.add_systems(Update, move || {
        // (All of it, not only the number: `loud.n` would copy that.)
        let loud = &mut loud;
        loud.n += 1;
        println!("tick {}", loud.n);
    });
}
"#;
    let mut app = game();
    load(&mut app, source).unwrap();
    let mut said = logs(&mut app);
    said.extend(run(&mut app, 1));
    assert_eq!(said, ["tick 11", "tick 12"], "{:?}", reports(&mut app));
    load(&mut app, &format!("{source}\n// changed")).unwrap();
    let mut said = logs(&mut app);
    said.extend(run(&mut app, 1));
    assert_eq!(said, ["tick 13", "dropped at 13", "tick 11", "tick 12"]);
    assert_eq!(unload(&mut app), ["tick 13", "dropped at 13"]);
}

static RUST_DROPS: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// What [`DROP_ORDER`] does, in Rust: the order Bevy drops a system's
/// `Local`s and a closure system's captures in when it drops them.
fn rust_drop_order(app: &mut App) {
    #[derive(Default)]
    struct A(u32);
    impl Drop for A {
        fn drop(&mut self) {
            RUST_DROPS.lock().unwrap().push(format!("a {}", self.0));
        }
    }
    impl A {
        fn bump(&mut self) {
            self.0 += 1;
        }
    }
    #[derive(Default)]
    struct B(u32);
    impl Drop for B {
        fn drop(&mut self) {
            RUST_DROPS.lock().unwrap().push(format!("b {}", self.0));
        }
    }
    impl B {
        fn bump(&mut self) {
            self.0 += 1;
        }
    }
    fn two(mut a: Local<A>, mut b: Local<B>) {
        a.0 += 1;
        b.0 += 2;
    }
    app.add_systems(Update, two);
    let mut x = A(10);
    let mut y = B(20);
    app.add_systems(Update, move |mut l: Local<A>| {
        y.bump();
        x.bump();
        l.0 += 5;
    });
}

const DROP_ORDER: &str = r#"
#[derive(Default)]
struct A(u32);
impl Drop for A {
    fn drop(&mut self) { println!("a {}", self.0); }
}
impl A {
    fn bump(&mut self) { self.0 += 1; }
}
#[derive(Default)]
struct B(u32);
impl Drop for B {
    fn drop(&mut self) { println!("b {}", self.0); }
}
impl B {
    fn bump(&mut self) { self.0 += 1; }
}

fn two(mut a: Local<A>, mut b: Local<B>) {
    a.0 += 1;
    b.0 += 2;
}

pub fn plugin(app: &mut App) {
    app.add_systems(Update, two);
    let mut x = A(10);
    let mut y = B(20);
    app.add_systems(Update, move |mut l: Local<A>| {
        y.bump();
        x.bump();
        l.0 += 5;
    });
}
"#;

/// Two `Local`s of one system drop in the order they're written, and a
/// closure system's captures (in the order the closure captured them)
/// before its own `Local`s, as Bevy drops them.
#[test]
fn locals_and_captures_drop_in_bevys_order() {
    let mut bevy = App::new();
    rust_drop_order(&mut bevy);
    for _ in 0..3 {
        bevy.update();
    }
    drop(bevy);
    let expected = RUST_DROPS.lock().unwrap().clone();
    let mut app = game();
    load(&mut app, DROP_ORDER).unwrap();
    logs(&mut app);
    run(&mut app, 1);
    let said = unload(&mut app);
    // Each system's in Bevy's order (which system first isn't Bevy's to
    // say: here, the order they were added in).
    // (Three runs: the frame it loaded in, one more, the frame it goes in.)
    let of_two = |l: &&String| ["a 3", "b 6"].contains(&l.as_str());
    let split = |all: &[String]| -> (Vec<String>, Vec<String>) {
        all.iter().cloned().partition(|l| of_two(&l))
    };
    assert_eq!(split(&said), split(&expected), "{said:?}");
    assert_eq!(said.len(), 5, "{said:?}");
}

/// A drop that panics is reported as a failed call of the mod's; the
/// rest of the mod's drops still run, and its next version loads.
#[test]
fn a_drop_that_panics_is_reported_and_the_next_version_loads() {
    let source = r#"
#[derive(Default)]
struct Bad { n: u32 }
impl Drop for Bad {
    fn drop(&mut self) { panic!("bad drop at {}", self.n); }
}
#[derive(Default)]
struct Good { n: u32 }
impl Drop for Good {
    fn drop(&mut self) { println!("good drop at {}", self.n); }
}

fn tick(mut b: Local<Bad>, mut g: Local<Good>) {
    b.n += 1;
    g.n += 1;
}

pub fn plugin(app: &mut App) { app.add_systems(Update, tick); }
"#;
    let mut app = game();
    app.insert_resource(ModFailurePolicy::Always(FailureAction::DisableSystem));
    load(&mut app, source).unwrap();
    run(&mut app, 1);
    app.world_mut().write_message(LoadModSource {
        name: "owned.ox".to_owned(),
        source: LOCAL_DROP.to_owned(),
    });
    let mut said = Vec::new();
    let mut reported = Vec::new();
    for _ in 0..5 {
        app.update();
        said.extend(logs(&mut app));
        reported.extend(reports(&mut app));
    }
    let failed: Vec<_> = reported
        .iter()
        .filter_map(|r| match r {
            ModReport::Failed(f) => Some(f.error.clone()),
            _ => None,
        })
        .collect();
    assert!(
        failed.len() == 1 && failed[0].contains("bad drop at"),
        "{reported:?}"
    );
    assert!(
        reported
            .iter()
            .any(|r| matches!(r, ModReport::Loaded { .. })),
        "{reported:?}"
    );
    assert!(
        said.iter().any(|l| l.starts_with("good drop at")),
        "{said:?}"
    );
    assert!(said.contains(&"tick 2".to_owned()), "{said:?}");
}

/// A `Local` and a closure's captures owning a `String`, with an
/// `impl Drop` reading it: what it owns is there when it's dropped.
#[test]
fn a_drop_value_owning_a_string() {
    let source = r#"
#[derive(Default)]
struct Notes { text: String }
impl Drop for Notes {
    fn drop(&mut self) { println!("notes {}", self.text); }
}

fn write(mut notes: Local<Notes>) { notes.text.push('a'); }

pub fn plugin(app: &mut App) {
    app.add_systems(Update, write);
    let mut kept = Notes { text: String::from("c") };
    app.add_systems(Update, (move || kept.text.push('b')).after(write));
}
"#;
    let mut app = game();
    load(&mut app, source).unwrap();
    run(&mut app, 2);
    let said = unload(&mut app);
    assert_eq!(
        said,
        ["notes aaaa", "notes cbbbb"],
        "{:?}",
        reports(&mut app)
    );
}

/// Drops at a reload share the frame's fuel with the old version: those
/// it doesn't cover are let go without running (one warning says how
/// many), and the room of every `Local` (dropped, failed or let go) is
/// freed.
#[test]
fn drops_the_frames_fuel_doesnt_cover_are_let_go_and_freed() {
    let source = r#"
#[derive(Default)]
struct Cheap { s: String }
impl Drop for Cheap {
    fn drop(&mut self) { println!("cheap {}", self.s); }
}
#[derive(Default)]
struct Spin { n: u32 }
impl Drop for Spin {
    fn drop(&mut self) {
        loop {
            self.n = self.n.wrapping_add(1);
            if self.n == 0 { break; }
        }
        println!("spun");
    }
}

fn tick(
    mut a: Local<Cheap>,
    _b: Local<Spin>,
    _c: Local<Spin>,
    mut d: Local<Cheap>,
    mut e: Local<Cheap>,
    mut f: Local<Cheap>,
) {
    a.s.push('a');
    d.s.push('d');
    e.s.push('e');
    f.s.push('f');
}

pub fn plugin(app: &mut App) { app.add_systems(Update, tick); }
"#;
    let mut app = App::new();
    app.add_plugins((
        TaskPoolPlugin::default(),
        TimePlugin,
        AssetPlugin::default(),
        OxeonPlugin {
            // One spinning drop's budget and a half: the second's runs out.
            fuel_per_frame: Some(15_000_000),
            ..Default::default()
        },
    ))
    .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(
        100,
    )))
    .insert_resource(ModFailurePolicy::Always(FailureAction::DisableSystem));
    app.finish();
    app.cleanup();
    load(&mut app, source).unwrap();
    run(&mut app, 2);
    assert!(oxeon::reflect::kept_bytes(app.world(), "owned.ox") > 0);
    app.world_mut().write_message(LoadModSource {
        name: "owned.ox".to_owned(),
        source: "pub fn plugin(app: &mut App) {}".to_owned(),
    });
    let mut said = Vec::new();
    let mut reported = Vec::new();
    for _ in 0..5 {
        app.update();
        said.extend(logs(&mut app));
        reported.extend(reports(&mut app));
    }
    let failed: Vec<_> = reported
        .iter()
        .filter_map(|r| match r {
            ModReport::Failed(f) => Some(f.kind),
            _ => None,
        })
        .collect();
    // The first spin uses its budget up, the second the frame's rest;
    // `d`, `e` and `f` find none left.
    assert_eq!(
        failed,
        [ModFailureKind::OutOfFuel, ModFailureKind::OutOfFuel],
        "{reported:?}"
    );
    assert_eq!(
        said,
        [
            "cheap aaaa",
            "3 values with `Drop` were let go without dropping as the mod went: \
             the frame's fuel didn't cover them, or a call waited on the machine"
        ],
        "{reported:?}"
    );
    assert_eq!(oxeon::reflect::kept_bytes(app.world(), "owned.ox"), 0);
}

/// A closure system and a closure observer using one field of a struct
/// capture that field (`job.name`), as in Rust: it's kept between calls
/// and dropped once, when they go; the rest drops where the variable's
/// scope ends.
#[test]
fn closures_capture_a_structs_field() {
    let source = r#"
#[derive(Component)]
struct Marker;
#[derive(Component)]
struct Ping;

struct Name(String);
impl Drop for Name {
    fn drop(&mut self) { println!("drop {}", self.0); }
}
struct Job { name: Name, rest: Name, n: u32, text: String }

fn job(name: &str) -> Job {
    Job {
        name: Name(format!("{name}.name")),
        rest: Name(format!("{name}.rest")),
        n: 0,
        text: String::from("t"),
    }
}

fn setup(mut commands: Commands) {
    let mut job = job("observer");
    let e = commands.spawn(Marker).observe(move |_ping: On<Insert<Ping>>| {
        let name = &job.name;
        job.n += 1;
        job.text.push('!');
        println!("ping {} {} {}", name.0.len(), job.n, job.text);
    }).id();
    commands.entity(e).insert(Ping);
    commands.entity(e).insert(Ping);
    println!("set up");
}

pub fn plugin(app: &mut App) {
    let mut job = job("system");
    app.add_systems(Startup, setup);
    app.add_systems(Update, move || {
        let name = &mut job.name;
        name.0.push('+');
        job.n += 1;
        println!("tick {} {}", name.0, job.n);
    });
}
"#;
    let mut app = game();
    load(&mut app, source).unwrap();
    let mut said = logs(&mut app);
    said.extend(run(&mut app, 1));
    assert_eq!(
        said,
        [
            "drop system.rest",
            // (What `setup` says comes after what its commands cause.)
            "ping 13 1 t!",
            "ping 13 2 t!!",
            "set up",
            "drop observer.rest",
            "tick system.name+ 1",
            "tick system.name++ 2",
        ],
        "{:?}",
        reports(&mut app)
    );
    let mut gone = unload(&mut app);
    gone.retain(|l| l.starts_with("drop"));
    gone.sort();
    assert_eq!(gone, ["drop observer.name", "drop system.name+++"]);
}

/// A resource of a type holding itself through a `Vec` (a tree, as Bevy's
/// `FontSource` and its `List`) keeps what it owns across frames, nested
/// lists included.
#[test]
fn a_resource_holding_itself_through_a_vec_keeps_it() {
    let mut app = game();
    load(
        &mut app,
        r#"
#[derive(Clone, Debug)]
struct Node { name: String, kids: Vec<Node> }

#[derive(Resource)]
struct Tree { root: Node }

fn grow(mut t: ResMut<Tree>) {
    let n = t.root.kids.len();
    let leaf = Node { name: format!("k{n}"), kids: Vec::new() };
    match t.root.kids.last_mut() {
        Some(last) => last.kids.push(leaf.clone()),
        None => {}
    }
    t.root.kids.push(leaf);
    println!("{:?}", t.root);
}

pub fn plugin(app: &mut App) {
    app.insert_resource(Tree { root: Node { name: String::from("r"), kids: Vec::new() } });
    app.add_systems(Update, grow);
}
"#,
    )
    .unwrap();
    // (The frame it loaded in ran its system too.)
    let said = run(&mut app, 2);
    assert_eq!(
        said,
        [
            "Node { name: \"r\", kids: [Node { name: \"k0\", kids: [] }] }",
            "Node { name: \"r\", kids: [Node { name: \"k0\", kids: [Node { name: \"k1\", kids: [] }] }, Node { name: \"k1\", kids: [] }] }",
            "Node { name: \"r\", kids: [Node { name: \"k0\", kids: [Node { name: \"k1\", kids: [] }] }, Node { name: \"k1\", kids: [Node { name: \"k2\", kids: [] }] }, Node { name: \"k2\", kids: [] }] }",
        ],
        "{:?}",
        reports(&mut app)
    );
}

/// A kept value nesting deeper than the host walks (a 20-deep tree) works
/// in the mod, as in Rust, but saving or reflecting it fails whole: nothing
/// of it is left out silently.
#[test]
fn a_kept_value_too_deep_for_the_host_fails_to_save_whole() {
    let mut app = game();
    load(
        &mut app,
        r#"
#[derive(Clone, Debug)]
struct Node { kids: Vec<Node> }

fn depth(n: &Node) -> usize {
    match n.kids.first() {
        Some(k) => 1 + depth(k),
        None => 0,
    }
}

#[derive(Resource)]
struct Tree { root: Node }

fn grow(mut t: ResMut<Tree>) {
    if depth(&t.root) < 20 {
        for _ in 0..20 {
            let old = t.root.clone();
            t.root = Node { kids: vec![old] };
        }
    }
    println!("depth {}", depth(&t.root));
}

pub fn plugin(app: &mut App) {
    app.insert_resource(Tree { root: Node { kids: Vec::new() } });
    app.add_systems(Update, grow);
}
"#,
    )
    .unwrap();
    assert_eq!(run(&mut app, 2), ["depth 20"; 3], "{:?}", reports(&mut app));
    let err = oxeon::save::save_mods(app.world_mut()).unwrap_err();
    assert!(err.contains("`Tree`"), "{err}");
    assert!(err.contains("nests `Vec`s more than 16 deep"), "{err}");
    let err = mod_type(&app, "Tree")
        .reflect_resource(app.world())
        .unwrap_err();
    assert!(err.contains("nests `Vec`s more than 16 deep"), "{err}");
    // The mod goes on using it.
    assert_eq!(run(&mut app, 1), ["depth 20"], "{:?}", reports(&mut app));
}
