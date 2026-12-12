//! Fields that aren't numbers or structs of numbers, across the bridge:
//! enums and `Option`s, in the game's types and in the mods' own; `String`s
//! and `Vec`s, in the game's types.

use std::time::Duration;

use bevy_app::{App, TaskPoolPlugin};
use bevy_asset::AssetPlugin;
use bevy_ecs::prelude::*;
use bevy_math::Vec2;
use bevy_reflect::Reflect;
use bevy_time::{TimePlugin, TimeUpdateStrategy};
use oxeon::prelude::*;

#[derive(Reflect, Debug, Clone, PartialEq)]
enum Mode {
    Idle,
    Walk(f32),
    Jump { height: f32, twice: bool },
}

#[derive(Component, Reflect, Debug, Clone, PartialEq)]
#[reflect(Component)]
struct Mover {
    mode: Mode,
    target: Option<Vec2>,
    steps: u32,
}

/// Sent by the game, read by mods.
#[derive(Message, Reflect, Clone, Debug, PartialEq)]
struct Order {
    mode: Mode,
    to: Option<Vec2>,
}

/// Sent by mods, read by the game.
#[derive(Message, Reflect, Clone, Debug, PartialEq)]
struct Moved {
    mode: Mode,
    to: Option<Vec2>,
}

/// A thing in an [`Inventory`].
#[derive(Reflect, Debug, Clone, PartialEq)]
struct Item {
    name: String,
    count: u32,
}

#[derive(Component, Reflect, Debug, Clone, PartialEq)]
#[reflect(Component)]
struct Inventory {
    owner: String,
    items: Vec<Item>,
    path: Vec<Vec2>,
    notes: Vec<String>,
    grid: Vec<Vec<u8>>,
    label: Option<String>,
}

/// Sent by the game, answered by mods with [`Said`].
#[derive(Message, Reflect, Clone, Debug, PartialEq)]
struct Ask {
    who: String,
    words: Vec<String>,
}

#[derive(Message, Reflect, Clone, Debug, PartialEq)]
struct Said {
    who: String,
    words: Vec<String>,
}

fn game() -> App {
    let mut app = App::new();
    app.add_plugins((
        TaskPoolPlugin::default(),
        TimePlugin,
        AssetPlugin::default(),
        OxeonPlugin::default(),
    ))
    .expose_to_mods::<Mover>()
    .add_message::<Order>()
    .add_message::<Moved>()
    .expose_message_to_mods::<Order>()
    .expose_message_to_mods::<Moved>()
    .expose_to_mods::<Inventory>()
    .add_message::<Ask>()
    .add_message::<Said>()
    .expose_message_to_mods::<Ask>()
    .expose_message_to_mods::<Said>()
    .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(
        100,
    )));
    app.finish();
    app.cleanup();
    app
}

/// Loads a mod from text and runs frames until it has loaded.
fn load(app: &mut App, source: &str) {
    app.world_mut().write_message(LoadModSource {
        name: "fields.ox".to_owned(),
        source: source.to_owned(),
    });
    for _ in 0..5 {
        app.update();
        let reports: Vec<ModReport> = app
            .world_mut()
            .resource_mut::<bevy_ecs::message::Messages<ModReport>>()
            .drain()
            .collect();
        match reports.first() {
            Some(ModReport::Loaded { .. }) => return,
            Some(other) => panic!("{other:?}"),
            None => {}
        }
    }
    panic!("the mod didn't load");
}

fn movers(app: &mut App) -> Vec<(Entity, Mover)> {
    let mut q = app.world_mut().query::<(Entity, &Mover)>();
    let mut all: Vec<(Entity, Mover)> = q.iter(app.world()).map(|(e, m)| (e, m.clone())).collect();
    all.sort_by_key(|(e, _)| *e);
    all
}

/// What the mod's `step` does, in Rust.
fn step(m: &Mover) -> Mover {
    let mode = match m.mode {
        Mode::Idle => Mode::Walk(1.0),
        Mode::Walk(speed) if speed >= 2.0 => Mode::Jump {
            height: speed * 3.0,
            twice: false,
        },
        Mode::Walk(speed) => Mode::Walk(speed + 1.0),
        Mode::Jump { twice: true, .. } => Mode::Idle,
        Mode::Jump { height, .. } => Mode::Jump {
            height,
            twice: true,
        },
    };
    let target = match m.target {
        Some(t) if t.x > 2.0 => None,
        Some(t) => Some(t + Vec2::X),
        None => Some(Vec2::ZERO),
    };
    Mover {
        mode,
        target,
        steps: m.steps + 1,
    }
}

const STEPPER: &str = r#"
fn spawn(mut commands: Commands) {
    commands.spawn(Mover {
        mode: Mode::Jump { height: 9.0, twice: true },
        target: None,
        steps: 0,
    });
}

fn step(mut q: Query<&mut Mover>, mut moved: MessageWriter<Moved>) {
    for mut m in &mut q {
        m.steps += 1;
        let mode = match &m.mode {
            Mode::Idle => Mode::Walk(1.0),
            Mode::Walk(speed) => {
                if *speed >= 2.0 {
                    Mode::Jump { height: *speed * 3.0, twice: false }
                } else {
                    Mode::Walk(*speed + 1.0)
                }
            }
            Mode::Jump { height, twice } => {
                if *twice { Mode::Idle } else { Mode::Jump { height: *height, twice: true } }
            }
        };
        m.mode = mode;
        m.target = match m.target {
            Some(t) => if t.x > 2.0 { None } else { Some(t + Vec2::X) },
            None => Some(Vec2::ZERO),
        };
        if let Mode::Jump { height, .. } = &m.mode {
            moved.write(Moved { mode: Mode::Jump { height: *height, twice: false }, to: m.target });
        }
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, spawn);
    app.add_systems(Update, step);
}
"#;

/// A mod matches on the game's enums, changes their variants and fields,
/// and sets and clears `Option`s; spawns a component holding them, and
/// sends a message holding them. Each comes back as the game's own types.
#[test]
fn enums_and_options_cross_both_ways() {
    let mut app = game();
    let first = Mover {
        mode: Mode::Idle,
        target: Some(Vec2::new(1.0, 0.0)),
        steps: 0,
    };
    let game_side = app.world_mut().spawn(first.clone()).id();
    load(&mut app, STEPPER);
    for _ in 0..7 {
        app.update();
    }
    let all = movers(&mut app);
    assert_eq!(all.len(), 2, "the game's mover and the mod's: {all:?}");
    for (e, m) in &all {
        let mut expected = if *e == game_side {
            first.clone()
        } else {
            Mover {
                mode: Mode::Jump {
                    height: 9.0,
                    twice: true,
                },
                target: None,
                steps: 0,
            }
        };
        for _ in 0..m.steps {
            expected = step(&expected);
        }
        assert!(m.steps >= 6, "{m:?}");
        assert_eq!(m, &expected);
    }
    // Every jump the mod saw, as the game's message.
    let moved: Vec<Moved> = app
        .world_mut()
        .resource_mut::<bevy_ecs::message::Messages<Moved>>()
        .drain()
        .collect();
    assert!(!moved.is_empty());
    for m in &moved {
        assert!(matches!(m.mode, Mode::Jump { twice: false, .. }), "{m:?}");
    }
    assert!(
        moved.contains(&Moved {
            mode: Mode::Jump {
                height: 9.0,
                twice: false
            },
            to: Some(Vec2::new(3.0, 0.0)),
        }) || moved.contains(&Moved {
            mode: Mode::Jump {
                height: 6.0,
                twice: false
            },
            to: None,
        }),
        "{moved:?}"
    );
}

/// The game's messages reach mods with their enums and `Option`s.
#[test]
fn mods_read_enums_in_the_games_messages() {
    let mut app = game();
    let e = app
        .world_mut()
        .spawn(Mover {
            mode: Mode::Idle,
            target: None,
            steps: 0,
        })
        .id();
    load(
        &mut app,
        r#"
        fn obey(mut orders: MessageReader<Order>, mut q: Query<&mut Mover>) {
            for order in orders.read() {
                for mut m in &mut q {
                    m.mode = match &order.mode {
                        Mode::Walk(speed) => Mode::Walk(*speed * 2.0),
                        Mode::Jump { height, twice } => Mode::Jump { height: *height + 1.0, twice: !*twice },
                        Mode::Idle => Mode::Idle,
                    };
                    m.target = order.to;
                    m.steps += 1;
                }
            }
        }
        pub fn plugin(app: &mut App) { app.add_systems(Update, obey); }
        "#,
    );
    let orders = [
        (Mode::Walk(1.5), Some(Vec2::new(4.0, 5.0)), Mode::Walk(3.0)),
        (
            Mode::Jump {
                height: 2.0,
                twice: false,
            },
            None,
            Mode::Jump {
                height: 3.0,
                twice: true,
            },
        ),
        (Mode::Idle, Some(Vec2::ONE), Mode::Idle),
    ];
    for (i, (mode, to, then)) in orders.into_iter().enumerate() {
        app.world_mut().write_message(Order {
            mode: mode.clone(),
            to,
        });
        app.update();
        let m = app.world().get::<Mover>(e).unwrap();
        assert_eq!(
            (&m.mode, m.target, m.steps),
            (&then, to, i as u32 + 1),
            "after {mode:?}"
        );
    }
}

/// The bindings declare the game's enums, and `Option` fields as they are.
#[test]
fn bindings_declare_enums_and_options() {
    let app = game();
    let bindings = app.world().resource::<oxeon::OxeonBindings>();
    assert!(
        bindings.declarations.contains(
            "pub enum Mode {\n    Idle,\n    Walk(f32),\n    Jump { height: f32, twice: bool },\n}"
        ),
        "{}",
        bindings.declarations
    );
    assert!(
        bindings
            .declarations
            .contains("    pub target: Option<Vec2>,\n"),
        "{}",
        bindings.declarations
    );
    // Declared once, though three exposed types use it.
    assert_eq!(bindings.declarations.matches("pub enum Mode").count(), 1);
}

fn logs(app: &mut App) -> Vec<String> {
    app.world_mut()
        .resource_mut::<bevy_ecs::message::Messages<ModLog>>()
        .drain()
        .map(|l| l.text)
        .collect()
}

fn runner_mod(extra: &str) -> String {
    format!(
        r#"
        #[derive(Clone, Copy, Debug)]
        enum Phase {{ Wait(u32), Go {{ speed: f32 }}, Done }}

        #[derive(Component, Clone, Copy)]
        struct Runner {{ phase: Phase, next: Option<u32>{extra} }}

        fn spawn(mut commands: Commands) {{
            commands.spawn(Runner {{ phase: Phase::Wait(1), next: Some(5){init} }});
        }}

        fn run(mut q: Query<&mut Runner>) {{
            for mut r in &mut q {{
                r.phase = match r.phase {{
                    Phase::Wait(0) => Phase::Go {{ speed: 1.5 }},
                    Phase::Wait(n) => Phase::Wait(n - 1),
                    Phase::Go {{ speed }} => if speed > 3.0 {{ Phase::Done }} else {{ Phase::Go {{ speed: speed * 2.0 }} }},
                    Phase::Done => Phase::Done,
                }};
                r.next = match r.next {{ Some(n) => Some(n + 1), None => None }};
                println!("{{:?}} {{:?}}", r.phase, r.next);
            }}
        }}

        pub fn plugin(app: &mut App) {{
            app.add_systems(Startup, spawn);
            app.add_systems(Update, run);
        }}
        "#,
        init = if extra.is_empty() { "" } else { ", lives: 3" },
    )
}

/// A mod's own component with enum and `Option` fields: reflected as
/// dynamic enums, changed through reflection, saved and loaded by variant
/// name, and kept when the mod is reloaded with another layout.
#[test]
fn mods_own_types_hold_enums() {
    use bevy_reflect::ReflectRef;
    use bevy_reflect::enums::DynamicEnum;
    use bevy_reflect::structs::DynamicStruct;
    use oxeon::reflect::{FieldType, ModTypes};
    use oxeon::save::{SavedValue, load_mods, save_mods};

    let mut app = game();
    load(&mut app, &runner_mod(""));
    app.update();
    let printed = logs(&mut app);
    assert_eq!(
        printed.last().map(String::as_str),
        Some("Go { speed: 1.5 } Some(7)"),
        "{printed:?}"
    );

    let runner = app
        .world()
        .resource::<ModTypes>()
        .get("fields.ox", "Runner")
        .expect("Runner")
        .clone();
    let types: Vec<(&str, &FieldType)> = runner
        .fields
        .iter()
        .map(|f| (f.name.as_str(), &f.ty))
        .collect();
    assert_eq!(
        types,
        [
            ("phase", &FieldType::Enum("crate::Phase".into())),
            ("next", &FieldType::Enum("Option<u32>".into()))
        ]
    );
    let entity = app
        .world_mut()
        .query::<bevy_ecs::world::EntityRef>()
        .iter(app.world())
        .find(|e| e.contains_id(runner.component.unwrap()))
        .map(|e| e.id())
        .expect("the runner");
    let value = runner.reflect(app.world(), entity).expect("a value");
    let ReflectRef::Struct(s) = value.reflect_ref() else {
        panic!("{value:?}")
    };
    let ReflectRef::Enum(phase) = s.field("phase").unwrap().reflect_ref() else {
        panic!("{value:?}")
    };
    assert_eq!(phase.variant_name(), "Go");
    assert_eq!(
        phase.field("speed").unwrap().try_downcast_ref::<f32>(),
        Some(&1.5)
    );
    let ReflectRef::Enum(next) = s.field("next").unwrap().reflect_ref() else {
        panic!("{value:?}")
    };
    assert_eq!(
        (
            next.variant_name(),
            next.field_at(0).unwrap().try_downcast_ref::<u32>()
        ),
        ("Some", Some(&7))
    );

    // Set it to `Wait(4)` and `None` through reflection: the mod sees both.
    let mut wait = bevy_reflect::tuple::DynamicTuple::default();
    wait.insert(4u32);
    let mut patch = DynamicStruct::default();
    patch.insert("phase", DynamicEnum::new("Wait", wait));
    patch.insert("next", DynamicEnum::new("None", ()));
    runner.apply(app.world_mut(), entity, &patch).unwrap();
    app.update();
    assert_eq!(logs(&mut app), ["Wait(3) None"]);
    let unknown = DynamicEnum::new("Sleep", ());
    let mut patch = DynamicStruct::default();
    patch.insert("phase", unknown);
    let err = runner.apply(app.world_mut(), entity, &patch).unwrap_err();
    assert!(err.contains("no variant `Sleep`"), "{err}");

    // Saved by variant name, and loaded into another session.
    let saved = save_mods(app.world_mut());
    let value = &saved.entities[0].components[0].value;
    let SavedValue::Struct(fields) = value else {
        panic!("{value:?}")
    };
    let json = serde_json::to_string(&fields["phase"]).unwrap();
    assert_eq!(json, r#"{"Wait":{"0":3}}"#);
    assert_eq!(
        serde_json::to_string(&fields["next"]).unwrap(),
        r#"{"None":{}}"#
    );
    let json = serde_json::to_string(&saved).unwrap();
    let mut second = game();
    load(
        &mut second,
        &runner_mod("").replace(
            "fn spawn(mut commands: Commands) {",
            "fn spawn(mut commands: Commands) { return;",
        ),
    );
    logs(&mut second);
    let report = load_mods(
        second.world_mut(),
        &serde_json::from_str(&json).unwrap(),
        &mut Default::default(),
    );
    assert!(report.is_clean(), "{report:?}");
    second.update();
    assert_eq!(logs(&mut second), ["Wait(2) None"]);

    // A new version of the mod, with a field more: the values move over
    // (its `Startup` spawns another runner, which holds `Some`).
    load(&mut app, &runner_mod(", lives: u8"));
    app.update();
    let printed = logs(&mut app);
    assert!(
        printed
            .iter()
            .any(|l| l.starts_with("Wait(") && l.ends_with(" None")),
        "{printed:?}"
    );
}

/// What the mod's `tidy` does, in Rust.
fn tidy(inv: &Inventory) -> Inventory {
    let mut inv = inv.clone();
    inv.owner.push('!');
    let n = inv.items.len();
    inv.items.push(Item {
        name: format!("item{n}"),
        count: 0,
    });
    for item in inv.items.iter_mut() {
        item.count += 1;
    }
    inv.path.push(Vec2::new(n as f32, 0.5));
    if inv.path.len() > 3 {
        inv.path.remove(0);
    }
    inv.notes.push(inv.owner.clone());
    inv.grid.push(vec![n as u8; n % 3]);
    inv.label = match &inv.label {
        None => Some("a".to_owned()),
        Some(l) if l.len() > 2 => None,
        Some(l) => Some(format!("{l}b")),
    };
    inv
}

const TIDY: &str = r#"
fn spawn(mut commands: Commands) {
    commands.spawn(Inventory {
        owner: String::from("mod"),
        items: vec![Item { name: String::from("seed"), count: 7 }],
        path: Vec::new(),
        notes: vec![String::from("made by a mod")],
        grid: vec![vec![1, 2], Vec::new()],
        label: Some(String::from("ab")),
    });
}

fn tidy(mut q: Query<&mut Inventory>) {
    for mut inv in &mut q {
        inv.owner.push('!');
        let n = inv.items.len();
        inv.items.push(Item { name: format!("item{n}"), count: 0 });
        for item in inv.items.iter_mut() {
            item.count += 1;
        }
        inv.path.push(Vec2::new(n as f32, 0.5));
        if inv.path.len() > 3 {
            inv.path.remove(0);
        }
        let owner = inv.owner.clone();
        inv.notes.push(owner);
        inv.grid.push(vec![n as u8; n % 3]);
        inv.label = match &inv.label {
            None => Some(String::from("a")),
            Some(l) => if l.len() > 2 { None } else { Some(format!("{l}b")) },
        };
    }
}

fn answer(mut asks: MessageReader<Ask>, mut said: MessageWriter<Said>) {
    for ask in asks.read() {
        let mut words = Vec::new();
        for w in ask.words.iter().rev() {
            words.push(w.to_uppercase());
        }
        said.write(Said { who: format!("{} said", ask.who), words });
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, spawn);
    app.add_systems(Update, (tidy, answer));
}
"#;

fn inventories(app: &mut App) -> Vec<(Entity, Inventory)> {
    let mut q = app.world_mut().query::<(Entity, &Inventory)>();
    let mut all: Vec<(Entity, Inventory)> =
        q.iter(app.world()).map(|(e, i)| (e, i.clone())).collect();
    all.sort_by_key(|(e, _)| *e);
    all
}

/// A mod grows, changes and shrinks the `String`s and `Vec`s of the game's
/// component (`Vec`s of structs, of `String`s, of `Vec`s, an
/// `Option<String>`), spawns one holding them, and answers the game's
/// messages holding them with its own. Each comes back as the game's
/// types, the same as the Rust model's.
#[test]
fn strings_and_vecs_cross_both_ways() {
    let mut app = game();
    let first = Inventory {
        owner: "game".to_owned(),
        items: vec![Item {
            name: "sword".to_owned(),
            count: 1,
        }],
        path: vec![Vec2::ONE],
        notes: Vec::new(),
        grid: Vec::new(),
        label: None,
    };
    let game_side = app.world_mut().spawn(first.clone()).id();
    load(&mut app, TIDY);
    for _ in 0..6 {
        app.update();
    }
    let all = inventories(&mut app);
    assert_eq!(all.len(), 2, "the game's inventory and the mod's: {all:?}");
    for (e, inv) in &all {
        let (mut expected, start) = if *e == game_side {
            (first.clone(), 1)
        } else {
            (
                Inventory {
                    owner: "mod".to_owned(),
                    items: vec![Item {
                        name: "seed".to_owned(),
                        count: 7,
                    }],
                    path: Vec::new(),
                    notes: vec!["made by a mod".to_owned()],
                    grid: vec![vec![1, 2], Vec::new()],
                    label: Some("ab".to_owned()),
                },
                1,
            )
        };
        let steps = inv.items.len() - start;
        assert!(steps >= 4, "{inv:?}");
        for _ in 0..steps {
            expected = tidy(&expected);
        }
        assert_eq!(inv, &expected);
    }
    // The game asks; the mod answers.
    app.world_mut().write_message(Ask {
        who: "ünïcode".to_owned(),
        words: vec!["one".to_owned(), String::new(), "three".to_owned()],
    });
    app.world_mut().write_message(Ask {
        who: "nobody".to_owned(),
        words: Vec::new(),
    });
    app.update();
    let said: Vec<Said> = app
        .world_mut()
        .resource_mut::<bevy_ecs::message::Messages<Said>>()
        .drain()
        .collect();
    assert_eq!(
        said,
        vec![
            Said {
                who: "ünïcode said".to_owned(),
                words: vec!["THREE".to_owned(), String::new(), "ONE".to_owned()],
            },
            Said {
                who: "nobody said".to_owned(),
                words: Vec::new(),
            },
        ]
    );
}

/// A mod's own components, resources and messages can't hold a `String`
/// or a `Vec`: Bevy keeps them as their bytes, which would point into the
/// mod's memory of one call. Each is refused when it's used, saying why.
#[test]
fn mods_own_types_holding_strings_are_refused() {
    for (decl, use_it) in [
        (
            "#[derive(Component)] struct Tag { name: String }",
            "fn go(mut commands: Commands) { commands.spawn(Tag { name: String::from(\"x\") }); }",
        ),
        (
            "#[derive(Message, Clone)] struct Note { lines: Vec<u32> }",
            "fn go(mut w: MessageWriter<Note>) { w.write(Note { lines: vec![1] }); }",
        ),
        (
            "#[derive(Message, Clone)] struct Note { lines: Vec<u32> }",
            "fn go(mut r: MessageReader<Note>) { for _ in r.read() {} }",
        ),
        (
            "#[derive(Resource, Default)] struct Book { pages: Vec<u32> }",
            "fn go(b: Res<Book>) {}\nfn plugin_extra(app: &mut App) { app.init_resource::<Book>(); }",
        ),
    ] {
        let mut app = game();
        app.world_mut().write_message(LoadModSource {
            name: "fields.ox".to_owned(),
            source: format!(
                "{decl}\n{use_it}\npub fn plugin(app: &mut App) {{ {} app.add_systems(Update, go); }}",
                if use_it.contains("plugin_extra") {
                    "plugin_extra(app);"
                } else {
                    ""
                }
            ),
        });
        let mut seen = Vec::new();
        for _ in 0..5 {
            app.update();
            seen.extend(
                app.world_mut()
                    .resource_mut::<bevy_ecs::message::Messages<ModReport>>()
                    .drain(),
            );
        }
        assert!(
            seen.iter().any(|r| matches!(r, ModReport::Failed(f)
                if f.error.contains("holds a `String` or a `Vec`, which only the game's types can")
                    && f.error.starts_with('`') && !f.error.contains("fields.ox::"))),
            "{decl}: {seen:?}"
        );
    }
}
