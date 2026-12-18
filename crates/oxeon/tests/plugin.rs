use std::time::{Duration, Instant};

use bevy_app::{App, TaskPoolPlugin};
use bevy_asset::{AssetPlugin, AssetServer, Assets, Handle, LoadState};
use bevy_ecs::prelude::*;
use bevy_reflect::Reflect;
use bevy_time::{TimePlugin, TimeUpdateStrategy};
use bevy_transform::components::Transform;
use oxeon::prelude::*;

#[derive(Component, Reflect, Debug)]
#[reflect(Component)]
struct Health(f32);

#[derive(Resource, Reflect, Default, Debug, PartialEq)]
#[reflect(Resource)]
struct Score {
    changed: u32,
    added: u32,
}

#[derive(Message, Reflect, Clone)]
struct Hit {
    damage: f32,
}

#[derive(Message, Reflect, Clone, Debug, PartialEq)]
struct Scored {
    total: u32,
}

#[derive(Component, Reflect)]
#[reflect(Component)]
struct Regen {
    per_sec: f32,
}

/// A headless game where each frame lasts 100 ms.
fn game(assets: &str) -> App {
    let mut app = App::new();
    app.add_plugins((
        TaskPoolPlugin::default(),
        TimePlugin,
        AssetPlugin {
            file_path: assets.into(),
            ..Default::default()
        },
        OxeonPlugin::default(),
    ))
    .expose_to_mods::<Health>()
    .expose_to_mods::<Regen>()
    .expose_to_mods::<Score>()
    .expose_to_mods::<Transform>()
    .init_resource::<Score>()
    .add_message::<Hit>()
    .add_message::<Scored>()
    .expose_message_to_mods::<Hit>()
    .expose_message_to_mods::<Scored>()
    .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(
        100,
    )));
    app.finish();
    app.cleanup();
    app
}

fn load(app: &mut App, path: &str) -> Handle<OxeonSource> {
    let handle = app
        .world()
        .resource::<AssetServer>()
        .load::<OxeonSource>(path.to_owned());
    app.world_mut().spawn(OxeonMod(handle.clone()));
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        app.update();
        match app.world().resource::<AssetServer>().load_state(&handle) {
            LoadState::Loaded => break,
            LoadState::Failed(err) => panic!("mod failed to load: {err}"),
            _ if Instant::now() > deadline => panic!("timed out loading mod"),
            _ => std::thread::sleep(Duration::from_millis(5)),
        }
    }
    // The frame after loading compiles the mod and runs it once.
    app.update();
    handle
}

fn health(app: &App, entity: Entity) -> f32 {
    app.world()
        .get::<Health>(entity)
        .expect("entity has health")
        .0
}

#[test]
fn loads_example_mod_source() {
    let mut app = game("../../examples");
    let handle = load(&mut app, "mods/regen.ox");
    let sources = app.world().resource::<Assets<OxeonSource>>();
    assert!(
        sources
            .get(&handle)
            .expect("asset is loaded")
            .source
            .contains("fn regen")
    );
}

#[test]
fn mod_systems_change_game_components() {
    let mut app = game("tests");
    let regenerating = app
        .world_mut()
        .spawn((Health(10.0), Regen { per_sec: 2.0 }))
        .id();
    let plain = app.world_mut().spawn(Health(5.0)).id();
    load(&mut app, "mods/regen.ox");

    let before = health(&app, regenerating);
    assert!(before > 10.0, "the mod ran: {before}");
    for frame in 1..=5 {
        app.update();
        let now = health(&app, regenerating);
        let expected = before + 2.0 * 0.1 * frame as f32;
        assert!(
            (now - expected).abs() < 1e-4,
            "frame {frame}: {now}, expected {expected}"
        );
    }
    assert_eq!(
        health(&app, plain),
        5.0,
        "entities without `Regen` aren't matched"
    );
}

#[test]
fn a_mod_that_never_returns_is_disabled() {
    let mut app = game("examples/assets");
    let entity = app.world_mut().spawn(Health(1.0)).id();
    load(&mut app, "mods/spin.ox");
    // The failed call never wrote back, and the game keeps running.
    assert_eq!(health(&app, entity), 1.0);
    for _ in 0..3 {
        app.update();
    }
    assert_eq!(health(&app, entity), 1.0);
}

#[test]
fn a_mod_with_errors_does_not_run() {
    let mut app = game("examples/assets");
    let entity = app.world_mut().spawn(Health(1.0)).id();
    load(&mut app, "mods/broken.ox");
    app.update();
    assert_eq!(health(&app, entity), 1.0);
}

#[test]
fn mods_use_enums_and_match() {
    let mut app = game("examples/assets");
    let weak = app.world_mut().spawn(Health(1.0)).id();
    let strong = app.world_mut().spawn(Health(200.0)).id();
    load(&mut app, "mods/tiers.ox");
    // Low jumps to 5, Mid doubles until High, which leaves it alone below
    // its cap. How many frames ran during loading varies, so check the
    // path rather than exact frames.
    let path = [5.0, 10.0, 20.0, 40.0, 80.0];
    let mut seen = vec![health(&app, weak)];
    for _ in 0..6 {
        app.update();
        seen.push(health(&app, weak));
    }
    assert!(seen.iter().all(|h| path.contains(h)), "{seen:?}");
    assert!(
        seen.windows(2).all(|w| w[1] == w[0] * 2.0 || w[1] == w[0]),
        "{seen:?}"
    );
    assert_eq!(seen.last(), Some(&80.0));
    assert_eq!(health(&app, strong), 100.0, "High caps at 100");
}

#[test]
fn mods_use_option_from_the_prelude() {
    let mut app = game("examples/assets");
    let low = app.world_mut().spawn(Health(3.0)).id();
    let high = app.world_mut().spawn(Health(50.0)).id();
    load(&mut app, "mods/option.ox");
    app.update();
    assert_eq!(health(&app, low), 10.0);
    assert_eq!(health(&app, high), 50.0);
}

#[test]
fn mods_spawn_filter_and_despawn() {
    let mut app = game("examples/assets");
    let doomed = app.world_mut().spawn(Health(4.0)).id();
    let protected = app
        .world_mut()
        .spawn((Health(4.0), Regen { per_sec: 0.0 }))
        .id();
    load(&mut app, "mods/commands.ox");
    for _ in 0..6 {
        app.update();
    }
    // `poison` only touches entities without `Regen`; `reap` despawned the
    // ones it brought to zero, including the mod's own `Health(2.0)`.
    assert!(app.world().get_entity(doomed).is_err(), "despawned");
    assert_eq!(health(&app, protected), 4.0);
    let mut q = app.world_mut().query::<(&Health, Option<&Regen>)>();
    let mut seen: Vec<(f32, Option<f32>)> = q
        .iter(app.world())
        .map(|(h, r)| (h.0, r.map(|r| r.per_sec)))
        .collect();
    seen.sort_by(|a, b| a.partial_cmp(b).unwrap());
    // The test's protected entity, and the two the mod spawned with `Regen`
    // (one through `insert`).
    assert_eq!(seen, [(1.0, Some(5.0)), (3.0, Some(0.0)), (4.0, Some(0.0))]);
}

#[test]
fn mods_use_resources_and_change_filters() {
    let mut app = game("examples/assets");
    let ticking = app
        .world_mut()
        .spawn((Health(1.0), Regen { per_sec: 0.0 }))
        .id();
    app.world_mut().spawn(Health(1.0));
    load(&mut app, "mods/changes.ox");
    let start = app.world().resource::<Score>().changed;
    let added = app.world().resource::<Score>().added;
    assert_eq!(added, 2, "both entities count as added on the first run");
    // Each frame `touch` changes only the entity with `Regen`; the other is
    // left alone, so it doesn't count as changed again.
    for _ in 0..3 {
        app.update();
    }
    assert_eq!(app.world().resource::<Score>().changed, start + 3);
    // A new entity is added (and changed) once.
    app.world_mut().spawn(Health(5.0));
    app.update();
    let score = app.world().resource::<Score>();
    assert_eq!(
        *score,
        Score {
            changed: start + 5,
            added: 3
        }
    );
    // `Res<Score>` was read: the mod copied `added` into `Regen`.
    assert_eq!(app.world().get::<Regen>(ticking).unwrap().per_sec, 3.0);
}

#[test]
fn mods_define_their_own_components() {
    let mut app = game("examples/assets");
    let entity = app.world_mut().spawn(Health(10.0)).id();
    load(&mut app, "mods/poison.ox");
    for _ in 0..6 {
        app.update();
    }
    // Infected once (it then has `Poisoned`, so `Without<Poisoned>` skips
    // it), then three frames of poison.
    assert_eq!(health(&app, entity), 7.0);
    // The mod's component is a real component on the entity (its name,
    // `mods/poison.ox::Poisoned`, needs Bevy's `debug` feature to show).
    assert_eq!(app.world().inspect_entity(entity).unwrap().count(), 2);
}

#[test]
fn writes_the_bindings_file_for_editors() {
    let dir = std::env::temp_dir().join(format!("oxeon-bindings-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("oxeon-bindings.ox");
    let mut app = App::new();
    app.add_plugins((
        TaskPoolPlugin::default(),
        TimePlugin,
        AssetPlugin::default(),
        OxeonPlugin {
            bindings_file: Some(path.clone()),
            ..Default::default()
        },
    ))
    .expose_to_mods::<Health>()
    .expose_to_mods::<Regen>();
    app.finish();
    let text = std::fs::read_to_string(&path).expect("written");
    assert!(text.contains("pub struct Health(pub f32);"), "{text}");
    assert!(
        text.contains("pub struct Regen {\n    pub per_sec: f32,\n}"),
        "{text}"
    );
    // Only the game's types (editors add Bevy's), and valid Oxeon.
    assert!(!text.contains("struct Commands"), "{text}");
    assert!(oxeon_compiler::compile(&text).is_ok(), "{text}");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn mods_use_components_whose_fields_are_structs() {
    let mut app = game("tests");
    let rust_side = app
        .world_mut()
        .spawn(Transform::from_xyz(5.0, 0.0, 0.0))
        .id();
    load(&mut app, "mods/moves.ox");
    for _ in 0..3 {
        app.update();
    }
    let mut q = app.world_mut().query::<(Entity, &Transform)>();
    let all: Vec<(Entity, Transform)> = q.iter(app.world()).map(|(e, t)| (e, *t)).collect();
    assert_eq!(all.len(), 2, "the game's entity and the mod's");
    let (_, game_t) = all.iter().find(|(e, _)| *e == rust_side).unwrap();
    // `drift` ran in each update after loading, 100 ms each: +1 per frame.
    assert!(game_t.translation.x > 5.5, "{game_t:?}");
    assert_eq!((game_t.translation.y, game_t.scale.y), (0.0, 2.0));
    let (_, mod_t) = all.iter().find(|(e, _)| *e != rust_side).unwrap();
    assert_eq!((mod_t.translation.y, mod_t.translation.z), (2.0, 3.0));
    assert_eq!(mod_t.scale.y, 2.0);
    // `rotate_z(0.5)` once a frame (including the first, whose time delta
    // is 0), the same as Bevy's to float precision.
    let angle = 2.0 * game_t.rotation.z.atan2(game_t.rotation.w);
    let frames = (angle / 0.5).round() as usize;
    assert!(frames >= 2, "{angle}");
    let mut expected = Transform::IDENTITY;
    for _ in 0..frames {
        expected.rotate_z(0.5);
    }
    assert!(
        game_t.rotation.abs_diff_eq(expected.rotation, 1e-6),
        "{:?} vs {:?}",
        game_t.rotation,
        expected.rotation
    );
}

#[test]
fn transform_bindings_declare_its_field_types() {
    let app = game("tests");
    let bindings = app.world().resource::<oxeon::OxeonBindings>();
    let text = &bindings.declarations;
    assert!(text.contains("#[derive(Clone, Copy, Debug, PartialEq)]\npub struct Transform {\n    pub translation: Vec3,\n    pub rotation: Quat,\n    pub scale: Vec3,\n}"), "{text}");
    assert!(
        text.contains("pub fn rotate_z(&mut self, angle: f32)"),
        "{text}"
    );
    // `Vec3` and `Quat` are Bevy's math types, in the prelude with their
    // methods: not declared again.
    assert!(!text.contains("pub struct Vec3"), "{text}");
    assert!(bindings.prelude.contains("pub struct Vec3"));
}

#[test]
fn mods_read_and_send_messages() {
    let mut app = game("examples/assets");
    let target = app.world_mut().spawn(Health(5.0)).id();
    load(&mut app, "mods/messages.ox");
    assert_eq!(health(&app, target), 5.0, "no hits yet");

    app.world_mut().write_message(Hit { damage: 2.0 });
    app.update();
    assert_eq!(health(&app, target), 3.0, "each hit is read once");
    app.update();
    assert_eq!(health(&app, target), 3.0);

    // A killing hit: the mod's own `Killed` message reaches its `score`
    // system, which reports back with the game's `Scored`.
    app.world_mut().write_message(Hit { damage: 4.0 });
    app.update();
    assert_eq!(health(&app, target), -1.0);
    assert_eq!(app.world().resource::<Score>().added, 10);
    let scored: Vec<Scored> = app
        .world_mut()
        .resource_mut::<Messages<Scored>>()
        .drain()
        .collect();
    assert_eq!(scored, [Scored { total: 10 }]);
}

#[test]
fn each_call_gets_a_fresh_heap() {
    let mut app = game("tests");
    app.world_mut().spawn(Health(3.0));
    app.world_mut().spawn(Health(42.0));
    load(&mut app, "mods/lists.ox");
    let before = app.world().resource::<Score>().added;
    // 1.2 MiB per frame that nothing frees: 100 frames would pass the
    // 64 MiB limit if the heap weren't reset between calls (and a heap over
    // the host's data would garble the score).
    for _ in 0..100 {
        app.update();
    }
    let score = app.world().resource::<Score>();
    assert_eq!(score.changed, 42 + 1000);
    assert_eq!(score.added, before + 100, "the mod ran every frame");
}

/// Runs frames until the game reports on a mod (a source sent in one frame
/// is compiled in the next), and returns the reports.
fn next_reports(app: &mut App) -> Vec<ModReport> {
    for _ in 0..5 {
        app.update();
        let reports: Vec<ModReport> = app
            .world_mut()
            .resource_mut::<bevy_ecs::message::Messages<ModReport>>()
            .drain()
            .collect();
        if !reports.is_empty() {
            return reports;
        }
    }
    panic!("no report after 5 frames");
}

fn load_source(app: &mut App, source: &str) {
    app.world_mut().write_message(LoadModSource {
        name: "playground/heal.ox".to_owned(),
        source: source.to_owned(),
    });
}

/// Mods given as text (as a playground's editor does): loaded, replaced,
/// kept when the new text doesn't compile, disabled when they fail, and
/// unloaded, each with a report.
#[test]
fn mods_load_from_source_text_and_report() {
    let mut app = game("tests");
    let e = app.world_mut().spawn(Health(0.0)).id();
    let healing = |amount: &str| {
        format!(
            "fn heal(mut q: Query<&mut Health>) {{ for mut h in &mut q {{ h.0 += {amount}; }} }}\n\
             pub fn plugin(app: &mut App) {{ app.add_systems(Update, heal); }}"
        )
    };
    load_source(&mut app, &healing("1.0"));
    assert_eq!(
        next_reports(&mut app),
        [ModReport::Loaded {
            name: "playground/heal.ox".to_owned(),
            systems: vec!["heal".to_owned()],
            notes: Vec::new(),
        }]
    );
    let after_load = health(&app, e);
    app.update();
    assert_eq!(health(&app, e), after_load + 1.0);

    // A new version replaces it.
    load_source(&mut app, &healing("100.0"));
    assert!(matches!(
        &next_reports(&mut app)[..],
        [ModReport::Loaded { .. }]
    ));
    let replaced = health(&app, e);
    app.update();
    assert_eq!(health(&app, e), replaced + 100.0);

    // One that doesn't compile: the previous version keeps running.
    load_source(
        &mut app,
        "fn heal(q: Query<&mut Health>) { let x: u32 = 1.5; }",
    );
    match &next_reports(&mut app)[..] {
        [
            ModReport::CompileFailed {
                name,
                errors,
                diagnostics,
                source,
                kept_previous,
            },
        ] => {
            assert_eq!(name, "playground/heal.ox");
            assert!(errors[0].contains("mismatched types"), "{errors:?}");
            assert!(kept_previous);
            // The errors themselves, with their spans in the source, and
            // their codes as rustc's.
            assert_eq!(diagnostics[0].code, Some("E0308"));
            assert_eq!(&source[diagnostics[0].span.range()], "1.5");
        }
        other => panic!("{other:?}"),
    }
    let kept = health(&app, e);
    app.update();
    assert_eq!(health(&app, e), kept + 100.0);

    // One that runs forever: reported, with the reason.
    load_source(
        &mut app,
        "fn heal(mut q: Query<&mut Health>) { loop {} }\n\
         pub fn plugin(app: &mut App) { app.add_systems(Update, heal); }",
    );
    let mut seen = next_reports(&mut app);
    if !seen.iter().any(|r| matches!(r, ModReport::Failed(_))) {
        seen.extend(next_reports(&mut app));
    }
    assert!(
        seen.iter().any(|r| matches!(r, ModReport::Failed(f)
            if f.system == "heal" && f.kind == ModFailureKind::OutOfFuel
                && f.error.contains("fuel"))),
        "{seen:?}"
    );

    // Unloaded: nothing runs any more.
    load_source(&mut app, &healing("1.0"));
    next_reports(&mut app);
    app.world_mut().write_message(UnloadMod {
        name: "playground/heal.ox".to_owned(),
    });
    for _ in 0..3 {
        app.update();
    }
    let unloaded = health(&app, e);
    app.update();
    app.update();
    assert_eq!(health(&app, e), unloaded);
}

fn drain_logs(app: &mut App) -> Vec<(LogLevel, String)> {
    app.world_mut()
        .resource_mut::<bevy_ecs::message::Messages<ModLog>>()
        .drain()
        .map(|l| (l.level, l.text))
        .collect()
}

/// `info!`, `println!` and the rest reach the game as `ModLog`s, filled in
/// on the host; what a failing system logged before failing too.
#[test]
fn mods_log_messages() {
    let mut app = game("tests");
    // The mod stops, and the game goes on.
    app.insert_resource(ModFailurePolicy::Always(FailureAction::DisableMod));
    app.world_mut().spawn(Health(2.5));
    app.world_mut()
        .spawn((Health(7.0), Transform::from_xyz(1.0, 2.0, 3.0)));
    load_source(
        &mut app,
        r#"
        #[derive(Debug, Clone, Copy)]
        struct Pair { a: u8, b: (bool, char) }

        fn report(q: Query<&Health>, t: Query<&Transform>) {
            let n = 3;
            for h in &q {
                info!("health {:.1}, {h:?}", h.0);
            }
            for t in &t {
                warn!("at {} / {:?}", t.translation, t.translation);
            }
            let p = Pair { a: 7, b: (true, 'x') };
            println!("{p:?} {n:>4} {:#x} {:+.2e}", 255u32, 1500.0f64);
            debug!("{:#?}", p);
            error!("{{literal}} {0} {0}", n);
            if n == 3 {
                panic!("stop");
            }
        }
        pub fn plugin(app: &mut App) { app.add_systems(Update, report); }
        "#,
    );
    let reports = next_reports(&mut app);
    assert!(
        matches!(
            &reports[..],
            [ModReport::Loaded { .. }, ModReport::Failed(_)]
        ),
        "{reports:?}"
    );
    let mut logs = drain_logs(&mut app);
    // (A query visits entities in no promised order, as in Bevy.)
    logs.sort_by(|(a, x), (b, y)| (*a as u8, x).cmp(&(*b as u8, y)));
    assert_eq!(
        logs,
        [
            (
                LogLevel::Debug,
                "Pair {\n    a: 7,\n    b: (\n        true,\n        'x',\n    ),\n}".to_owned()
            ),
            (LogLevel::Info, "health 2.5, Health(2.5)".to_owned()),
            (LogLevel::Info, "health 7.0, Health(7.0)".to_owned()),
            (
                LogLevel::Warn,
                "at [1, 2, 3] / Vec3(1.0, 2.0, 3.0)".to_owned()
            ),
            (LogLevel::Error, "{literal} 3 3".to_owned()),
            (
                LogLevel::Print,
                "Pair { a: 7, b: (true, 'x') }    3 0xff +1.50e3".to_owned()
            ),
        ]
    );
}

/// Entities print as Bevy prints them, including ones the system spawned.
#[test]
fn mods_log_entities_like_bevy() {
    let mut app = game("tests");
    app.world_mut().spawn_empty();
    let e = app.world_mut().spawn(Regen { per_sec: 1.0 }).id();
    load_source(
        &mut app,
        r#"
        fn report(mut commands: Commands, q: Query<(Entity, &Regen)>) {
            for (e, _) in &q {
                info!("{e:?} {:>6}|", e);
                let new = commands.spawn(Health(1.0)).id();
                info!("spawned {new}");
            }
        }
        pub fn plugin(app: &mut App) { app.add_systems(Startup, report); }
        "#,
    );
    next_reports(&mut app);
    let logs = drain_logs(&mut app);
    let spawned = app
        .world_mut()
        .query_filtered::<Entity, With<Health>>()
        .single(app.world())
        .unwrap();
    assert_eq!(
        logs,
        [
            (LogLevel::Info, format!("{e:?} {e:>6}|")),
            (LogLevel::Info, format!("spawned {spawned}")),
        ]
    );
}

/// A mod's own resources: added in `plugin` with `init_resource` (zeros)
/// or `insert_resource`, used with `Res`/`ResMut`, kept across a reload
/// when `init_resource` adds them, and removed with the mod.
#[test]
fn mods_define_their_own_resources() {
    let mut app = game("tests");
    let mod_source = |extra: &str| {
        format!(
            r#"
            #[derive(Resource, Default)]
            struct Counter {{ ticks: u32, total: f32 }}

            #[derive(Resource)]
            struct Settings {{ step: f32, on: bool }}

            fn count(mut c: ResMut<Counter>, s: Res<Settings>) {{
                if s.on {{
                    c.ticks += 1;
                    c.total += s.step;
                }}
                info!("{{}} {{}}", c.ticks, c.total);
            }}

            pub fn plugin(app: &mut App) {{
                app.init_resource::<Counter>()
                    .insert_resource(Settings {{ step: {extra}, on: true }})
                    .add_systems(Update, count);
            }}
            "#
        )
    };
    load_source(&mut app, &mod_source("0.5"));
    let reports = next_reports(&mut app);
    assert!(
        matches!(&reports[..], [ModReport::Loaded { .. }]),
        "{reports:?}"
    );
    drain_logs(&mut app);
    app.update();
    app.update();
    let logs = drain_logs(&mut app);
    let last = &logs.last().expect("it logged").1;
    assert!(last.ends_with(" 1.5") && last.starts_with("3 "), "{logs:?}");

    // A reload keeps the counter (`init_resource`) and replaces the
    // settings (`insert_resource`).
    load_source(&mut app, &mod_source("10.0"));
    next_reports(&mut app);
    let logs = drain_logs(&mut app);
    assert_eq!(logs.last().map(|l| l.1.as_str()), Some("5 12"), "{logs:?}");

    // Removing the mod removes its resources.
    app.world_mut().write_message(UnloadMod {
        name: "playground/heal.ox".to_owned(),
    });
    for _ in 0..3 {
        app.update();
    }
    let left = app
        .world_mut()
        .query::<bevy_ecs::world::EntityRef>()
        .iter(app.world())
        .filter(|e| {
            e.archetype().components().iter().any(|c| {
                app.world()
                    .components()
                    .get_name(*c)
                    .is_some_and(|n| n.ends_with("(resource)"))
            })
        })
        .count();
    assert_eq!(left, 0);
}

#[test]
fn mod_resources_must_be_added_first() {
    let mut app = game("tests");
    load_source(
        &mut app,
        r#"
        #[derive(Resource)]
        struct Lost { n: u32 }
        fn use_it(l: Res<Lost>) {}
        pub fn plugin(app: &mut App) { app.add_systems(Update, use_it); }
        "#,
    );
    let reports = next_reports(&mut app);
    match &reports[..] {
        [
            ModReport::Loaded { .. },
            ModReport::Failed(ModFailure { error, .. }),
        ] => {
            assert!(error.contains("app.init_resource::<Lost>()"), "{error}")
        }
        r => panic!("{r:?}"),
    }
}

#[test]
fn mod_resources_need_their_derives() {
    let mut app = game("tests");
    load_source(
        &mut app,
        r#"
        struct Plain { n: u32 }
        #[derive(Resource)]
        struct NoDefault { n: u32 }
        pub fn plugin(app: &mut App) {
            app.insert_resource(Plain { n: 1 }).init_resource::<NoDefault>();
        }
        "#,
    );
    match &next_reports(&mut app)[..] {
        [ModReport::CompileFailed { errors, .. }] => {
            let text = errors.join("\n");
            assert!(text.contains("`Plain` isn't a resource"), "{text}");
            assert!(
                text.contains("`NoDefault` doesn't implement `Default`"),
                "{text}"
            );
        }
        r => panic!("{r:?}"),
    }
}

/// `rand::random` and friends: in range, and the same for the same seed.
#[test]
fn mods_get_random_numbers() {
    let rolls = |seed: u64| {
        let mut app = App::new();
        app.add_plugins((
            TaskPoolPlugin::default(),
            TimePlugin,
            AssetPlugin::default(),
            OxeonPlugin {
                runtime: oxeon_runtime::RuntimeConfig {
                    random_seed: Some(seed),
                    ..Default::default()
                },
                ..Default::default()
            },
        ));
        app.finish();
        app.cleanup();
        load_source(
            &mut app,
            r#"
            fn roll() {
                let d: u8 = rand::random_range(1..=6);
                let x = rand::random_range(-2.0..2.0f32);
                let unit: f64 = rand::random();
                let big: u64 = rand::random();
                println!("{d} {x} {unit} {big} {}", rand::random_bool(0.5));
            }
            pub fn plugin(app: &mut App) { app.add_systems(Update, roll); }
            "#,
        );
        // Every line from the first roll on, however many frames loading
        // takes: the same seed gives the same lines.
        let mut lines = Vec::new();
        for _ in 0..100 {
            app.update();
            lines.extend(drain_logs(&mut app).into_iter().map(|(_, text)| text));
            if lines.len() >= 12 {
                break;
            }
        }
        lines.truncate(12);
        lines
    };
    let a = rolls(1);
    assert_eq!(a.len(), 12, "{a:?}");
    for line in &a {
        let parts: Vec<&str> = line.split(' ').collect();
        let d: u8 = parts[0].parse().unwrap();
        let x: f32 = parts[1].parse().unwrap();
        let unit: f64 = parts[2].parse().unwrap();
        assert!((1..=6).contains(&d) && (-2.0..2.0).contains(&x) && (0.0..1.0).contains(&unit));
    }
    assert_eq!(a, rolls(1), "the same seed gives the same numbers");
    assert_ne!(a, rolls(2));
}

/// With `restart_on_reload`, a new version of a mod starts from scratch:
/// what the old one spawned is gone, and so are its resources. Without it,
/// they stay (a game's state survives hot reloads).
#[test]
fn restart_on_reload_clears_what_a_mod_made() {
    let app_with = |restart: bool| {
        let mut app = App::new();
        app.add_plugins((
            TaskPoolPlugin::default(),
            TimePlugin,
            AssetPlugin::default(),
            OxeonPlugin {
                restart_on_reload: restart,
                ..Default::default()
            },
        ))
        .expose_to_mods::<Health>();
        app.finish();
        app.cleanup();
        app
    };
    let source = |hp: &str| {
        format!(
            "#[derive(Resource, Default)] struct Spawned {{ n: u32 }}\n\
             fn spawn(mut commands: Commands, mut s: ResMut<Spawned>) {{ commands.spawn(Health({hp})); s.n += 1; println!(\"{{}}\", s.n); }}\n\
             pub fn plugin(app: &mut App) {{ app.init_resource::<Spawned>().add_systems(Startup, spawn); }}"
        )
    };
    let healths = |app: &mut App| {
        let mut q = app.world_mut().query::<&Health>();
        let mut v: Vec<f32> = q.iter(app.world()).map(|h| h.0).collect();
        v.sort_by(f32::total_cmp);
        v
    };
    for restart in [true, false] {
        let mut app = app_with(restart);
        load_source(&mut app, &source("1.0"));
        next_reports(&mut app);
        load_source(&mut app, &source("2.0"));
        next_reports(&mut app);
        let logs: Vec<String> = drain_logs(&mut app).into_iter().map(|l| l.1).collect();
        if restart {
            assert_eq!(healths(&mut app), [2.0]);
            assert_eq!(
                logs.last().map(String::as_str),
                Some("1"),
                "the resource started over"
            );
        } else {
            assert_eq!(healths(&mut app), [1.0, 2.0]);
            assert_eq!(
                logs.last().map(String::as_str),
                Some("2"),
                "the resource was kept"
            );
        }
        app.world_mut().write_message(UnloadMod {
            name: "playground/heal.ox".to_owned(),
        });
        for _ in 0..3 {
            app.update();
        }
        assert_eq!(healths(&mut app).len(), if restart { 0 } else { 2 });
    }
}

/// A game's own Oxeon code (`add_mod_source`): methods on its types,
/// constants and enums, which mods use.
#[test]
fn games_add_oxeon_code_for_mods() {
    let mut app = App::new();
    app.add_plugins((
        TaskPoolPlugin::default(),
        TimePlugin,
        AssetPlugin::default(),
        OxeonPlugin::default(),
    ))
    .expose_to_mods::<Health>()
    .add_mod_source(
        "pub const FULL: f32 = 100.0;\n\
         pub enum Dose { Small, Big }\n\
         impl Health {\n\
             pub fn heal(&mut self, dose: Dose) { self.0 += match dose { Dose::Small => 1.0, Dose::Big => 10.0 }; }\n\
             pub fn is_full(&self) -> bool { self.0 >= FULL }\n\
         }",
    );
    app.finish();
    app.cleanup();
    assert!(
        app.world()
            .resource::<oxeon::OxeonBindings>()
            .declarations
            .contains("pub enum Dose")
    );
    let e = app.world_mut().spawn(Health(95.0)).id();
    load_source(
        &mut app,
        "fn heal(mut q: Query<&mut Health>) { for mut h in &mut q { if !h.is_full() { h.heal(Dose::Big); } } }\n\
         pub fn plugin(app: &mut App) { app.add_systems(Update, heal); }",
    );
    let reports = next_reports(&mut app);
    assert!(
        matches!(&reports[..], [ModReport::Loaded { .. }]),
        "{reports:?}"
    );
    app.update();
    assert_eq!(health(&app, e), 105.0);
}

/// The host sees a mod's types (names, kinds, fields, docs, components),
/// and reads and changes their values through Bevy reflection.
#[test]
fn mod_types_are_reflected() {
    use bevy_reflect::structs::DynamicStruct;
    use oxeon::reflect::{FieldType, ModTypeKind, ModTypes};
    let mut app = game("tests");
    load_source(
        &mut app,
        r#"
        /// Where a thing is going.
        #[derive(Component, Clone, Copy)]
        struct Mover {
            /// Units per second.
            speed: f32,
            heading: Vec2,
            active: bool,
        }

        #[derive(Resource, Default)]
        struct Ticks(u32);

        struct Unused { n: u8 }

        fn spawn(mut commands: Commands) {
            commands.spawn(Mover { speed: 2.5, heading: Vec2::new(1.0, 0.0), active: true });
        }

        fn tick(mut ticks: ResMut<Ticks>, q: Query<&Mover>) {
            ticks.0 += 1;
            for m in &q { println!("{} {}", m.speed, ticks.0); }
        }

        pub fn plugin(app: &mut App) {
            app.init_resource::<Ticks>();
            app.add_systems(Startup, spawn);
            app.add_systems(Update, tick);
        }
        "#,
    );
    next_reports(&mut app);
    app.update();

    let types = app.world().resource::<ModTypes>();
    let mover = types
        .get("playground/heal.ox", "Mover")
        .expect("Mover")
        .clone();
    assert_eq!(mover.kind, ModTypeKind::Component);
    assert_eq!(mover.qualified_name(), "playground/heal.ox::Mover");
    assert_eq!(mover.doc.as_deref(), Some("Where a thing is going."));
    let fields: Vec<(&str, &FieldType)> = mover
        .fields
        .iter()
        .map(|f| (f.name.as_str(), &f.ty))
        .collect();
    assert_eq!(
        fields,
        [
            ("speed", &FieldType::F32),
            ("heading", &FieldType::Struct("Vec2".into())),
            ("active", &FieldType::Bool)
        ]
    );
    assert_eq!(
        mover.field("speed").unwrap().doc.as_deref(),
        Some("Units per second.")
    );
    let component = mover.component.expect("a Bevy component");
    assert_eq!(types.by_component(component).unwrap().path, "Mover");
    let ticks = types.get("playground/heal.ox", "Ticks").unwrap().clone();
    assert_eq!(ticks.kind, ModTypeKind::Resource);
    assert!(ticks.tuple);
    // A struct that's neither: plain, if it's described at all.
    assert!(
        types
            .get("playground/heal.ox", "Unused")
            .is_none_or(|t| t.kind == ModTypeKind::Plain)
    );

    // Read the spawned entity's Mover.
    let entity = app
        .world_mut()
        .query::<bevy_ecs::world::EntityRef>()
        .iter(app.world())
        .find(|e| e.contains_id(component))
        .map(|e| e.id())
        .expect("the mover");
    let value = mover
        .reflect(app.world(), entity)
        .unwrap()
        .expect("a value");
    let bevy_reflect::ReflectRef::Struct(s) = value.reflect_ref() else {
        panic!("{value:?}")
    };
    assert_eq!(
        s.field("speed").unwrap().try_downcast_ref::<f32>(),
        Some(&2.5)
    );
    assert_eq!(
        s.field("active").unwrap().try_downcast_ref::<bool>(),
        Some(&true)
    );
    let bevy_reflect::ReflectRef::Struct(h) = s.field("heading").unwrap().reflect_ref() else {
        panic!()
    };
    assert_eq!(h.field("x").unwrap().try_downcast_ref::<f32>(), Some(&1.0));

    // Change the speed: the mod sees it.
    let mut patch = DynamicStruct::default();
    patch.insert("speed", 9.0f32);
    mover.apply(app.world_mut(), entity, &patch).unwrap();
    drain_logs(&mut app);
    app.update();
    let logs = drain_logs(&mut app);
    assert!(logs.last().unwrap().1.starts_with("9 "), "{logs:?}");
    // A field of the wrong type is an error.
    let mut wrong = DynamicStruct::default();
    wrong.insert("speed", 1u8);
    assert!(
        mover
            .apply(app.world_mut(), entity, &wrong)
            .unwrap_err()
            .contains("is a `f32`")
    );

    // The resource, read and set.
    let value = ticks
        .reflect_resource(app.world())
        .unwrap()
        .expect("the resource");
    let bevy_reflect::ReflectRef::TupleStruct(t) = value.reflect_ref() else {
        panic!("{value:?}")
    };
    assert!(*t.field(0).unwrap().try_downcast_ref::<u32>().unwrap() >= 2);
    let mut set = bevy_reflect::tuple_struct::DynamicTupleStruct::default();
    set.insert(100u32);
    ticks.apply_resource(app.world_mut(), &set).unwrap();
    app.update();
    let logs = drain_logs(&mut app);
    assert!(logs.last().unwrap().1.ends_with(" 101"), "{logs:?}");

    // Removing the mod forgets its types.
    app.world_mut().write_message(UnloadMod {
        name: "playground/heal.ox".to_owned(),
    });
    for _ in 0..3 {
        app.update();
    }
    assert_eq!(app.world().resource::<ModTypes>().iter().count(), 0);
}

/// Saving what a mod holds to JSON and loading it into another session,
/// where the mod's struct has changed: fields match by name, numbers
/// convert, entity references follow their entities.
#[test]
fn mod_data_is_saved_and_loaded() {
    use oxeon::save::{SavedMods, load_mods, save_mods};
    use std::collections::HashMap;
    let source = |fields: &str, init: &str, print: &str| {
        format!(
            "#[derive(Component, Clone, Copy)]\n\
             struct Unit {{ {fields} }}\n\
             #[derive(Resource, Default)]\n\
             struct Turn {{ n: u32 }}\n\
             fn spawn(mut commands: Commands) {{\n\
                 let leader = commands.spawn(Unit {{ {init}, follows: Entity::PLACEHOLDER }}).id();\n\
                 commands.spawn(Unit {{ {init}, follows: leader }});\n\
             }}\n\
             fn turn(mut t: ResMut<Turn>, q: Query<(Entity, &Unit)>) {{ t.n += 1; for (e, u) in &q {{ println!(\"{print}\", e, u.hp, u.follows, t.n); }} }}\n\
             pub fn plugin(app: &mut App) {{ app.init_resource::<Turn>(); app.add_systems(Startup, spawn); app.add_systems(Update, turn); }}"
        )
    };
    // The first session: units with hp (f32) and a name tag, two turns in.
    let mut first = game("tests");
    load_source(
        &mut first,
        &source(
            "hp: f32, tag: u8, follows: Entity",
            "hp: 7.0, tag: 3",
            "{} hp {} follows {:?} turn {}",
        ),
    );
    let reports = next_reports(&mut first);
    assert!(
        matches!(&reports[..], [ModReport::Loaded { notes, .. }] if notes.is_empty()),
        "{reports:?}"
    );
    first.update();
    let saved = save_mods(first.world_mut()).unwrap();
    assert_eq!(saved.entities.len(), 2);
    let json = serde_json::to_string(&saved).unwrap();
    assert!(json.contains("\"hp\":7.0"), "{json}");

    // The second session: `hp` is an i32 now, `tag` is gone, `armor` is new.
    // Its Startup system doesn't spawn anything (the save has the units).
    let mut second = game("tests");
    let changed = source(
        "hp: i32, armor: u8, follows: Entity",
        "hp: 1, armor: 9",
        "{} hp {} follows {:?} turn {}",
    )
    .replace(
        "fn spawn(mut commands: Commands) {",
        "fn spawn(mut commands: Commands) { return;",
    );
    load_source(&mut second, &changed);
    next_reports(&mut second);
    let saved: SavedMods = serde_json::from_str(&json).unwrap();
    let mut entities = HashMap::new();
    let report = load_mods(second.world_mut(), &saved, &mut entities);
    assert!(report.unknown.iter().any(|f| f == "Unit.tag"), "{report:?}");
    assert!(
        report.missing.iter().any(|f| f == "Unit.armor"),
        "{report:?}"
    );
    assert!(
        report.mismatched.is_empty() && report.unknown_types.is_empty(),
        "{report:?}"
    );
    drain_logs(&mut second);
    second.update();
    let logs: Vec<String> = drain_logs(&mut second).into_iter().map(|l| l.1).collect();
    assert_eq!(logs.len(), 2, "{logs:?}");
    // hp came through as an i32; the turn count kept going.
    assert!(
        logs.iter()
            .all(|l| l.contains(" hp 7 ") && l.ends_with("turn 3")),
        "{logs:?}"
    );
    // The follower follows the leader's new entity.
    let new_ids: Vec<String> = entities.values().map(|e| format!("{e:?}")).collect();
    assert!(
        logs.iter().any(|l| new_ids
            .iter()
            .any(|id| l.contains(&format!("follows {id}")))),
        "{logs:?} {new_ids:?}"
    );
}

/// A reload that changes a component's or resource's fields keeps what
/// entities hold: by field name or earlier name, numbers converted, the
/// game's migrations applied, new fields at zero.
#[test]
fn reloads_move_data_to_new_layouts() {
    let mut app = game("tests");
    app.add_mod_migration("Unit", |v| {
        if let oxeon::save::SavedValue::Struct(f) = v
            && let Some(oxeon::save::SavedValue::Float(hp)) = f.get_mut("hp")
        {
            *hp *= 2.0;
        }
    });
    load_source(
        &mut app,
        "#[derive(Component)] struct Unit { hp: f32, tag: u8 }\n\
         #[derive(Resource, Default)] struct Tally { points: u32 }\n\
         fn spawn(mut commands: Commands) { commands.spawn(Unit { hp: 3.5, tag: 7 }); }\n\
         fn score(mut s: ResMut<Tally>) { s.points += 10; }\n\
         pub fn plugin(app: &mut App) { app.init_resource::<Tally>(); app.add_systems(Startup, spawn); app.add_systems(Update, score); }",
    );
    next_reports(&mut app);
    app.update();
    // The new version: `hp` is `health` (an f64), `tag` is gone, `armor` is
    // new, and `points` is a u64. It spawns nothing.
    load_source(
        &mut app,
        "#[derive(Component)] struct Unit { #[oxeon(was = \"hp\")] health: f64, armor: u8 }\n\
         #[derive(Resource, Default)] struct Tally { points: u64, bonus: u32 }\n\
         fn show(s: Res<Tally>, q: Query<&Unit>) { for u in &q { println!(\"{} {} {} {}\", u.health, u.armor, s.points, s.bonus); } }\n\
         pub fn plugin(app: &mut App) { app.init_resource::<Tally>(); app.add_systems(Update, show); }",
    );
    let reports = next_reports(&mut app);
    assert!(
        matches!(&reports[..], [ModReport::Loaded { .. }]),
        "{reports:?}"
    );
    drain_logs(&mut app);
    app.update();
    let logs: Vec<String> = drain_logs(&mut app).into_iter().map(|l| l.1).collect();
    // One unit (the old one, moved), health 3.5 doubled, points kept.
    assert_eq!(logs.len(), 1, "{logs:?}");
    let parts: Vec<&str> = logs[0].split(' ').collect();
    assert_eq!(parts[0], "7");
    assert_eq!(parts[1], "0");
    assert!(parts[2].parse::<u64>().unwrap() >= 20, "{logs:?}");
    assert_eq!(parts[3], "0");
}

/// A mod never does less silently: a system `plugin` adds that can't be
/// compiled is a warning in the report, saying why.
#[test]
fn systems_that_wont_run_are_reported() {
    let mut app = game("tests");
    load_source(
        &mut app,
        "fn tick(time: Res<Time>) { m!(); }\n\
         fn add(a: u32, b: u32) -> u32 { a + b }\n\
         fn heal(mut q: Query<&mut Health>) { for mut h in &mut q { h.0 += 1.0; } }\n\
         pub fn plugin(app: &mut App) { app.add_systems(Update, (tick, add, heal)); }",
    );
    match &next_reports(&mut app)[..] {
        [ModReport::Loaded { systems, notes, .. }] => {
            assert_eq!(systems, &["heal".to_owned()]);
            let text = notes.join("\n");
            assert!(text.contains("`tick` is added to `Update` but won't run: it isn't compiled to WebAssembly yet"), "{text}");
            assert!(text.contains("`add` is added to `Update` but won't run: its parameters aren't all system parameters"), "{text}");
        }
        r => panic!("{r:?}"),
    }
}

#[test]
fn a_panicking_mod_says_why_and_where() {
    let mut app = game("tests");
    // The mod stops, and the game goes on.
    app.insert_resource(ModFailurePolicy::Always(FailureAction::DisableMod));
    load_source(
        &mut app,
        "fn pick(q: Query<&Health>) {\n\
         \x20   let ids: Vec<u32> = Vec::new();\n\
         \x20   info!(\"{}\", ids[3]);\n\
         }\n\
         pub fn plugin(app: &mut App) { app.add_systems(Update, pick); }",
    );
    let reports = next_reports(&mut app);
    match &reports[..] {
        [
            ModReport::Loaded { name, .. },
            ModReport::Failed(ModFailure {
                system,
                error,
                kind,
                ..
            }),
        ] => {
            assert_eq!(system, "pick");
            assert_eq!(*kind, ModFailureKind::Panic);
            assert_eq!(
                error,
                &format!(
                    "panicked at {name}:3:20: index out of bounds: the len is 0 but the index is 3"
                )
            );
        }
        r => panic!("{r:?}"),
    }
}

/// Text in a mod: `String`s, `format!` (written into the mod's heap by the
/// host, between the data the plugin passes in), and logging it.
#[test]
fn mods_use_text() {
    let mut app = game("tests");
    app.world_mut().spawn(Health(2.5));
    app.world_mut().spawn(Health(7.0));
    load_source(
        &mut app,
        r#"
        fn report(q: Query<&Health>) {
            let mut names = Vec::new();
            for h in &q {
                names.push(format!("hp {:.1}", h.0));
            }
            let joined = names.iter().fold(String::new(), |acc, n| acc + n.as_str() + ";");
            info!("{joined} {}", joined.len());
        }
        pub fn plugin(app: &mut App) { app.add_systems(Update, report); }
        "#,
    );
    let reports = next_reports(&mut app);
    assert!(
        matches!(&reports[..], [ModReport::Loaded { .. }]),
        "{reports:?}"
    );
    drain_logs(&mut app);
    app.update();
    let logs = drain_logs(&mut app);
    assert_eq!(logs.len(), 1, "{logs:?}");
    assert!(
        logs[0].1 == "hp 2.5;hp 7.0; 14" || logs[0].1 == "hp 7.0;hp 2.5; 14",
        "{logs:?}"
    );
}

/// The failures reported in the next `frames` frames: system, and what was
/// done.
fn failures(app: &mut App, frames: usize) -> Vec<(String, FailureAction)> {
    let mut out = Vec::new();
    for _ in 0..frames {
        app.update();
        let reports: Vec<ModReport> = app
            .world_mut()
            .resource_mut::<bevy_ecs::message::Messages<ModReport>>()
            .drain()
            .collect();
        for r in reports {
            if let ModReport::Failed(f) = r {
                out.push((f.system, f.action));
            }
        }
    }
    out
}

const FLAKY: &str = r#"
fn heal(mut q: Query<&mut Health>) {
    for mut h in &mut q {
        h.0 += 1.0;
    }
}
fn flaky(q: Query<&Health>) {
    for h in &q {
        if h.0 < 3.0 {
            panic!("low: {}", h.0);
        }
    }
}
fn broken(q: Query<&Health>) {
    let v: Vec<f32> = Vec::new();
    info!("{}", v[0]);
}
pub fn plugin(app: &mut App) { app.add_systems(Update, (heal, flaky, broken).chain()); }
"#;

/// By default, a mod's panic panics the game, with the mod's panic as the
/// payload: the game catches it as any other.
#[test]
fn the_game_catches_a_mod_panic() {
    let mut app = game("tests");
    app.world_mut().spawn(Health(0.0));
    load_source(&mut app, FLAKY);
    let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        failures(&mut app, 3);
    }));
    let payload = caught.expect_err("the game panicked");
    let panic = payload.downcast_ref::<ModPanic>().expect("a `ModPanic`");
    assert_eq!(panic.failure.system, "flaky");
    assert_eq!(panic.failure.kind, ModFailureKind::Panic);
    assert_eq!(panic.failure.action, FailureAction::Panic);
    assert_eq!(
        panic.to_string(),
        "mod playground/heal.ox: `flaky` failed: panicked at playground/heal.ox:10:13: low: 1"
    );
    // The world is whole when the panic arrives (the mods' resources are
    // back), so the game can see what happened, and save, before it exits.
    // (Bevy can't run another frame after any system panics.)
    let status = app.world().resource::<ModStatus>();
    let health = status.get("playground/heal.ox").expect("loaded");
    assert!(!health.running);
    assert_eq!(health.failures.len(), 1);
}

/// By default, a failure other than a panic stops the mod; `ModStatus`
/// says so.
#[test]
fn by_default_an_error_stops_the_mod() {
    let mut app = game("tests");
    load_source(
        &mut app,
        "fn fail() -> Result<(), String> { Err(\"no\".to_string()) }\n\
         pub fn plugin(app: &mut App) { app.add_systems(Update, fail); }",
    );
    let seen = failures(&mut app, 3);
    assert_eq!(seen, [("fail".to_owned(), FailureAction::DisableMod)]);
    let status = app.world().resource::<ModStatus>();
    assert!(!status.get("playground/heal.ox").expect("loaded").running);
}

/// With `Always(DisableMod)`, a mod stops at its first failure, and never
/// runs again.
#[test]
fn a_failing_mod_stops() {
    let mut app = game("tests");
    let e = app.world_mut().spawn(Health(0.0)).id();
    app.insert_resource(ModFailurePolicy::Always(FailureAction::DisableMod));
    load_source(&mut app, FLAKY);
    let seen = failures(&mut app, 3);
    assert_eq!(seen, [("flaky".to_owned(), FailureAction::DisableMod)]);
    let stopped = health(&app, e);
    failures(&mut app, 2);
    assert_eq!(health(&app, e), stopped);
    let status = app.world().resource::<ModStatus>();
    let health = status.get("playground/heal.ox").expect("loaded");
    assert!(!health.running);
    assert_eq!(
        health.failures.last().map(|f| f.error.as_str()),
        Some("panicked at playground/heal.ox:10:13: low: 1")
    );
}

/// With `Always(DisableSystem)`, a system that failed never runs again,
/// and from the next frame the mod's others run on.
#[test]
fn a_disabled_system_never_runs_again() {
    use FailureAction::DisableSystem;
    let mut app = game("tests");
    let e = app.world_mut().spawn(Health(0.0)).id();
    app.insert_resource(ModFailurePolicy::Always(DisableSystem));
    load_source(&mut app, FLAKY);
    let seen = failures(&mut app, 6);
    assert_eq!(
        seen,
        [
            ("flaky".to_owned(), DisableSystem),
            ("broken".to_owned(), DisableSystem)
        ]
    );
    let before = health(&app, e);
    app.update();
    assert_eq!(health(&app, e), before + 1.0);
    let status = app.world().resource::<ModStatus>();
    let health = status.get("playground/heal.ox").expect("loaded");
    assert!(health.running);
    assert_eq!(health.disabled_systems, ["broken", "flaky"]);
    assert_eq!(health.failures.len(), 2);
    assert!(!status.all_healthy());
}

/// The game's own policy decides, from the failure.
#[test]
fn a_custom_policy_decides() {
    let mut app = game("tests");
    let e = app.world_mut().spawn(Health(0.0)).id();
    app.insert_resource(ModFailurePolicy::Custom(std::sync::Arc::new(
        |f: &ModFailure| match f.system.as_str() {
            "flaky" => FailureAction::DisableSystem,
            _ => FailureAction::DisableMod,
        },
    )));
    load_source(&mut app, FLAKY);
    let seen = failures(&mut app, 4);
    assert_eq!(
        seen,
        [
            ("flaky".to_owned(), FailureAction::DisableSystem),
            ("broken".to_owned(), FailureAction::DisableMod)
        ]
    );
    let stopped = health(&app, e);
    failures(&mut app, 2);
    assert_eq!(health(&app, e), stopped);
}

/// A call that fails changes nothing: neither what it wrote before failing
/// nor what it asked for (a spawn).
#[test]
fn a_failed_call_changes_nothing() {
    let mut app = game("tests");
    app.insert_resource(ModFailurePolicy::Always(FailureAction::DisableMod));
    let e = app.world_mut().spawn(Health(3.0)).id();
    load_source(
        &mut app,
        "fn heal(mut q: Query<&mut Health>, mut c: Commands) {\n\
         \x20   for mut h in &mut q { h.0 += 1.0; }\n\
         \x20   c.spawn(Health(9.0));\n\
         \x20   let v = vec![1u8; 3];\n\
         \x20   info!(\"{}\", v[5]);\n\
         }\n\
         pub fn plugin(app: &mut App) { app.add_systems(Update, heal); }",
    );
    next_reports(&mut app);
    assert_eq!(health(&app, e), 3.0);
    let count = app.world_mut().query::<&Health>().iter(app.world()).count();
    assert_eq!(count, 1, "the spawn was dropped");
}

/// What a call asks of the game costs fuel, so a mod can't make the game
/// do unbounded work for a few instructions: spawning a hundred thousand
/// entities in one call runs out, and none of them is spawned.
#[test]
fn spawning_without_end_runs_out_of_fuel() {
    let mut app = game("tests");
    app.insert_resource(ModFailurePolicy::Always(FailureAction::DisableMod));
    load_source(
        &mut app,
        "fn flood(mut c: Commands) { for _ in 0..100000 { c.spawn(Health(1.0)); } }\n\
         pub fn plugin(app: &mut App) { app.add_systems(Update, flood); }",
    );
    let reports = next_reports(&mut app);
    match &reports[..] {
        [ModReport::Loaded { .. }, ModReport::Failed(f)] => {
            assert_eq!(f.kind, ModFailureKind::OutOfFuel, "{f:?}");
        }
        r => panic!("{r:?}"),
    }
    let count = app.world_mut().query::<&Health>().iter(app.world()).count();
    assert_eq!(count, 0, "nothing was spawned");
}

/// Allocating more than the mod may have is its own kind of failure, with
/// Rust's message.
#[test]
fn running_out_of_memory_is_reported() {
    let mut app = game("tests");
    load_source(
        &mut app,
        "fn grow(q: Query<&Health>) { let v: Vec<u8> = vec![0; 100000000]; info!(\"{}\", v.len()); }\n\
         pub fn plugin(app: &mut App) { app.add_systems(Update, grow); }",
    );
    let reports = next_reports(&mut app);
    match &reports[..] {
        [ModReport::Loaded { .. }, ModReport::Failed(f)] => {
            assert_eq!(f.kind, ModFailureKind::OutOfMemory, "{f:?}");
            assert_eq!(f.error, "memory allocation of 100000000 bytes failed");
        }
        r => panic!("{r:?}"),
    }
}

/// A system can return `Result<(), E>`: an `Err` is reported with its
/// `Display` text, and, like a panic, changes nothing: the call's writes
/// are undone.
#[test]
fn systems_return_errors() {
    let mut app = game("tests");
    let fine = app.world_mut().spawn(Health(5.0)).id();
    let low = app.world_mut().spawn(Health(0.0)).id();
    app.insert_resource(ModFailurePolicy::Always(FailureAction::DisableMod));
    load_source(
        &mut app,
        r#"
        use std::fmt;

        struct TooLow { hp: f32 }
        impl fmt::Display for TooLow {
            fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
                write!(f, "health {} is too low", self.hp)
            }
        }

        fn check(hp: f32) -> Result<f32, TooLow> {
            if hp < 2.0 { Err(TooLow { hp }) } else { Ok(hp) }
        }

        fn heal(mut q: Query<&mut Health>) -> Result<(), TooLow> {
            for mut h in &mut q {
                h.0 += 1.0;
                check(h.0)?;
            }
            Ok(())
        }

        pub fn plugin(app: &mut App) { app.add_systems(Update, heal); }
        "#,
    );
    let reports = next_reports(&mut app);
    assert!(
        reports.iter().any(|r| matches!(r, ModReport::Failed(f)
            if f.kind == ModFailureKind::Error && f.error == "health 1 is too low")),
        "{reports:?}"
    );
    // Neither entity changed, though one was healed before the `Err`.
    assert_eq!((health(&app, fine), health(&app, low)), (5.0, 0.0));
}

/// Bevy's `Result` (`use bevy::prelude::*`): `-> Result` holds any error,
/// which `?` and `into()` make a `BevyError`, reported with the error's
/// own `Display` text.
#[test]
fn systems_return_bevy_results() {
    let mut app = game("tests");
    app.world_mut().spawn(Health(5.0));
    app.insert_resource(ModFailurePolicy::Always(FailureAction::DisableMod));
    load_source(
        &mut app,
        r#"
        use bevy::prelude::*;

        fn rate(text: &str) -> Result<f32> {
            let r: f32 = text.parse()?;
            if r < 0.0 {
                return Err("negative rate".into());
            }
            Ok(r)
        }

        fn heal(mut q: Query<&mut Health>) -> Result {
            let r = rate("0.5")?;
            for mut h in &mut q {
                h.0 += r;
            }
            let n: i32 = "x2".parse()?;
            info!("{n}");
            Ok(())
        }

        pub fn plugin(app: &mut App) { app.add_systems(Update, heal); }
        "#,
    );
    let reports = next_reports(&mut app);
    assert!(
        reports.iter().any(|r| matches!(r, ModReport::Failed(f)
            if f.kind == ModFailureKind::Error && f.error == "invalid digit found in string")),
        "{reports:?}"
    );
}

/// A system without parameters returning a `Result` is also an ordinary
/// function, which the mod's own code can call.
#[test]
fn result_systems_can_be_called() {
    let mut app = game("tests");
    app.insert_resource(ModFailurePolicy::Always(FailureAction::DisableMod));
    load_source(
        &mut app,
        r#"
        fn count(n: u32) -> Result<(), String> {
            if n > 0 { Err(format!("{n} left")) } else { Ok(()) }
        }

        // (It runs first; a failure ends the mod's frame.)
        fn calls_tick(q: Query<&Health>) {
            if let Err(e) = tick() {
                info!("tick said: {e}");
            }
        }

        fn tick() -> Result<(), String> {
            count(1)
        }

        pub fn plugin(app: &mut App) { app.add_systems(Update, (calls_tick, tick).chain()); }
        "#,
    );
    let reports = next_reports(&mut app);
    assert!(
        reports.iter().any(|r| matches!(r, ModReport::Failed(f)
            if f.system == "tick" && f.kind == ModFailureKind::Error && f.error == "1 left")),
        "{reports:?}"
    );
    let logs = drain_logs(&mut app);
    assert!(
        logs.iter().any(|(_, t)| t == "tick said: 1 left"),
        "{logs:?}"
    );
}

/// A mod that catches its own panic (`std::panic::catch_unwind`) goes on:
/// even under the default policy, the game doesn't panic. The panic's
/// message is still logged, as Rust prints it, and what the panicking code
/// held is dropped.
#[test]
fn a_mod_catches_its_own_panic() {
    let mut app = game("tests");
    let e = app.world_mut().spawn(Health(1.0)).id();
    load_source(
        &mut app,
        r#"
        use std::panic;

        struct Guard;

        impl Drop for Guard {
            fn drop(&mut self) {
                info!("guard dropped");
            }
        }

        fn heal(mut q: Query<&mut Health>) {
            for mut h in &mut q {
                let first = panic::catch_unwind(|| {
                    let _g = Guard;
                    let v: Vec<f32> = Vec::new();
                    v[0]
                });
                h.0 += first.unwrap_or(10.0);
            }
        }

        pub fn plugin(app: &mut App) { app.add_systems(Update, heal); }
        "#,
    );
    let reports = next_reports(&mut app);
    assert!(
        matches!(&reports[..], [ModReport::Loaded { .. }]),
        "{reports:?}"
    );
    assert_eq!(health(&app, e), 11.0);
    let logs = drain_logs(&mut app);
    assert!(
        logs.iter().any(|(level, text)| *level == LogLevel::Panic
            && text.ends_with("index out of bounds: the len is 0 but the index is 0")),
        "{logs:?}"
    );
    assert!(logs.iter().any(|(_, t)| t == "guard dropped"), "{logs:?}");
}

/// `std::process::exit` in a mod: a mod can't end the game, and the
/// compiler refuses it (the runtime would make it a failure).
#[test]
fn a_mod_cant_exit_the_game() {
    let mut app = game("tests");
    load_source(
        &mut app,
        "fn quit() { std::process::exit(0); }\n\
         pub fn plugin(app: &mut App) { app.add_systems(Update, quit); }",
    );
    match &next_reports(&mut app)[..] {
        [ModReport::CompileFailed { errors, .. }] => {
            assert!(
                errors[0].contains("`std::process` isn't available to mods"),
                "{errors:?}"
            );
        }
        other => panic!("{other:?}"),
    }
}

/// A mod's systems are ordered as Bevy orders them: `.chain()`, `.before`
/// and `.after`. Systems with no order between them may run in either
/// order, or at the same time.
#[test]
fn systems_run_in_the_order_add_systems_gives() {
    let mut app = game("tests");
    load_source(
        &mut app,
        r#"
        fn c() { info!("c"); }
        fn b() { info!("b"); }
        fn a() { info!("a"); }
        fn e() { info!("e"); }
        fn d() { info!("d"); }
        fn f() { info!("f"); }

        pub fn plugin(app: &mut App) {
            app.add_systems(Update, (a, b, c).chain());
            app.add_systems(Update, (f, d.after(e), e));
        }
        "#,
    );
    next_reports(&mut app);
    let logs: Vec<String> = drain_logs(&mut app).into_iter().map(|(_, t)| t).collect();
    let at = |name: &str| {
        logs.iter()
            .position(|l| l == name)
            .unwrap_or_else(|| panic!("`{name}` ran: {logs:?}"))
    };
    assert_eq!(logs.len(), 6, "{logs:?}");
    assert!(at("a") < at("b") && at("b") < at("c"), "{logs:?}");
    assert!(at("e") < at("d"), "{logs:?}");
}

/// Mod systems run in parallel, with each other and with the game's: two
/// systems that touch different data are in Bevy's schedule with no
/// conflict between them.
#[test]
fn mod_systems_are_bevy_systems() {
    use bevy_ecs::schedule::Schedules;
    let mut app = game("tests");
    load_source(
        &mut app,
        r#"
        fn heal(mut q: Query<&mut Health>) { for mut h in &mut q { h.0 += 1.0; } }
        fn regen(mut q: Query<&mut Regen>) { for mut r in &mut q { r.per_sec += 1.0; } }
        fn read(q: Query<&Health>) { for h in &q { info!("{}", h.0); } }
        pub fn plugin(app: &mut App) { app.add_systems(Update, (heal, regen, read)); }
        "#,
    );
    next_reports(&mut app);
    let schedules = app.world().resource::<Schedules>();
    let graph = schedules
        .get(bevy_app::Update)
        .expect("an `Update` schedule")
        .graph();
    assert_eq!(graph.systems.len(), 3, "the mod's systems are in `Update`");
    // `heal` and `regen` write different components: no conflict. `heal`
    // and `read` conflict over `Health`.
    let conflicts = &graph.conflicting_systems().0;
    assert_eq!(conflicts.len(), 1, "{conflicts:?}");
}

/// A cycle in the order is a warning, and the systems run in the order
/// they're added.
#[test]
fn a_cycle_in_the_systems_order_is_a_warning() {
    let source = "fn a() {}\nfn b() {}\n\
                  pub fn plugin(app: &mut App) { app.add_systems(Update, (a.before(b), b.before(a))); }";
    let compiled = oxeon_compiler::compile_with_prelude(source, oxeon_compiler::bevy_prelude())
        .expect("it compiles");
    assert!(
        compiled.warnings.iter().any(|w| w
            .message
            .contains("the systems' order has a cycle (`a`, `b`)")),
        "{:?}",
        compiled.warnings
    );
}

/// Mod systems can be in Bevy's other schedules, such as `PostUpdate`.
#[test]
fn mod_systems_go_in_other_schedules() {
    let mut app = game("tests");
    let e = app.world_mut().spawn(Health(0.0)).id();
    load_source(
        &mut app,
        r#"
        fn heal(mut q: Query<&mut Health>) { for mut h in &mut q { h.0 += 1.0; } }
        pub fn plugin(app: &mut App) { app.add_systems(PostUpdate, heal); }
        "#,
    );
    let reports = next_reports(&mut app);
    assert!(
        reports
            .iter()
            .any(|r| matches!(r, ModReport::Loaded { notes, .. } if notes.is_empty())),
        "{reports:?}"
    );
    assert_eq!(health(&app, e), 1.0, "it ran in `PostUpdate`");
}

fn warnings(source: &str) -> Vec<String> {
    let compiled = oxeon_compiler::compile_with_prelude(source, oxeon_compiler::bevy_prelude())
        .expect("it compiles");
    compiled
        .warnings
        .iter()
        .filter(|w| w.code == Some("system_order_ambiguity"))
        .map(|w| w.render_plain("m.ox", source))
        .collect()
}

/// Two systems that use the same data, one changing it, with no order
/// between them get a warning, as Bevy's ambiguity detection gives.
#[test]
fn unordered_systems_that_conflict_get_a_warning() {
    let items = "#[derive(Component)] struct Poison(f32);\n\
        #[derive(Component)] struct Health(f32);\n\
        #[derive(Component)] struct Regen(f32);\n\
        fn heal(mut q: Query<&mut Health>) {}\n\
        fn show(q: Query<&Health>) {}\n\
        fn regen(mut q: Query<&mut Regen>) {}\n\
        fn hurt(mut q: Query<&mut Health, With<Poison>>) {}\n\
        fn mend(mut q: Query<&mut Health, Without<Poison>>) {}\n";
    let w = warnings(&format!(
        "{items}pub fn plugin(app: &mut App) {{ app.add_systems(Update, (heal, show, regen)); }}"
    ));
    assert_eq!(w.len(), 1, "{w:#?}");
    assert!(
        w[0].contains(
            "`heal` and `show` may run in either order: both use `Health` (`heal` changes it)"
        ),
        "{w:#?}"
    );
    assert!(
        w[0].contains("order them: `(heal, show).chain()`"),
        "{w:#?}"
    );
    // Ordered, in different schedules, or on entities no query shares:
    // no warning.
    for plugin in [
        "app.add_systems(Update, (heal, show).chain());",
        "app.add_systems(Update, heal); app.add_systems(PostUpdate, show);",
        "app.add_systems(Update, (show, heal.after(show)));",
        "app.add_systems(Update, (hurt, mend));",
        "app.add_systems(Startup, (heal, show));",
    ] {
        let w = warnings(&format!(
            "{items}pub fn plugin(app: &mut App) {{ {plugin} }}"
        ));
        assert!(w.is_empty(), "{plugin}: {w:#?}");
    }
    // Resources and messages too.
    let w = warnings(
        "#[derive(Resource, Default)] struct Count(u32);\nstruct Killed { n: u32 }\n\
         fn add(mut c: ResMut<Count>, mut out: MessageWriter<Killed>) {}\n\
         fn read(c: Res<Count>, mut k: MessageReader<Killed>) {}\n\
         pub fn plugin(app: &mut App) { app.init_resource::<Count>(); app.add_systems(Update, (add, read)); }",
    );
    assert_eq!(w.len(), 1, "{w:#?}");
    assert!(
        w[0].contains(
            "both use the resource `Count` (`add` changes it), `Killed` messages (`add` changes it)"
        ),
        "{w:#?}"
    );
}

/// A function added twice to one schedule is two systems, as in Bevy:
/// conflicting with each other, they get the ambiguity warning Bevy's
/// detection gives (`-- heal and heal`), unless chained; ordering
/// against them is refused, as Bevy refuses it when the schedule is
/// built (its `SystemTypeSet` has two instances).
#[test]
fn a_system_added_twice_is_two_systems_as_in_bevy() {
    use bevy_app::Update;
    use bevy_ecs::schedule::{LogLevel, ScheduleBuildSettings};

    fn heal(mut q: Query<&mut Health>) {
        for mut h in &mut q {
            h.0 += 1.0;
        }
    }
    fn show(q: Query<&Health>) {
        let _ = q.iter().count();
    }
    // Bevy: what it says when each schedule is built.
    let bevy = |add: fn(&mut App)| -> Option<String> {
        std::panic::catch_unwind(|| {
            let mut app = App::new();
            app.edit_schedule(Update, |s| {
                s.set_build_settings(ScheduleBuildSettings {
                    ambiguity_detection: LogLevel::Error,
                    ..Default::default()
                });
            });
            add(&mut app);
            app.update();
        })
        .err()
        .map(|e| e.downcast_ref::<String>().cloned().unwrap_or_default())
    };
    let twins = bevy(|app| {
        app.add_systems(Update, (heal, heal));
    })
    .expect("Bevy reports the twins");
    assert!(
        twins.contains("1 pairs of systems with conflicting data access"),
        "{twins}"
    );
    assert_eq!(
        bevy(|app| {
            app.add_systems(Update, (heal, heal).chain());
        }),
        None
    );
    let after = bevy(|app| {
        app.add_systems(Update, (heal, heal, show.after(heal)));
    })
    .expect("Bevy refuses it");
    assert!(after.contains("Tried to order against"), "{after}");
    let before = bevy(|app| {
        app.add_systems(Update, (heal, heal));
        app.add_systems(Update, show.before(heal));
    })
    .expect("Bevy refuses it");
    assert!(before.contains("Tried to order against"), "{before}");

    let items = "#[derive(Component)] struct Health(f32);\n\
        fn heal(mut q: Query<&mut Health>) {}\n\
        fn show(q: Query<&Health>) {}\n";
    let w = warnings(&format!(
        "{items}pub fn plugin(app: &mut App) {{ app.add_systems(Update, (heal, heal)); }}"
    ));
    assert_eq!(w.len(), 1, "{w:#?}");
    assert!(
        w[0].contains(
            "`heal` and `heal` may run in either order: both use `Health` (both change it)"
        ),
        "{w:#?}"
    );
    assert!(
        w[0].contains("order them: `(heal, heal).chain()`"),
        "{w:#?}"
    );
    for plugin in [
        "app.add_systems(Update, (heal, heal).chain());",
        "app.add_systems(Update, heal); app.add_systems(PostUpdate, heal);",
        "app.add_systems(Update, (show, show));",
    ] {
        let w = warnings(&format!(
            "{items}pub fn plugin(app: &mut App) {{ {plugin} }}"
        ));
        assert!(w.is_empty(), "{plugin}: {w:#?}");
    }
    for plugin in [
        "app.add_systems(Update, (heal, heal, show.after(heal)));",
        "app.add_systems(Update, (heal, heal)); app.add_systems(Update, show.before(heal));",
    ] {
        let source = format!("{items}pub fn plugin(app: &mut App) {{ {plugin} }}");
        let errors = compile_mod(&source)
            .err()
            .unwrap_or_else(|| panic!("{plugin}: refused"));
        assert!(
            errors.iter().any(|e| e.message.contains(
                "`heal` is added to `Update` more than once, so it can't be ordered against"
            )),
            "{plugin}: {errors:#?}"
        );
    }
    // In two schedules, once each: ordered as before.
    let source = format!(
        "{items}pub fn plugin(app: &mut App) {{ app.add_systems(Update, heal); app.add_systems(PostUpdate, (heal, show.after(heal))); }}"
    );
    assert!(compile_mod(&source).is_ok());
}

/// A game with its own Oxeon settings.
fn game_with(plugin: OxeonPlugin) -> App {
    let mut app = App::new();
    app.add_plugins((
        TaskPoolPlugin::default(),
        TimePlugin,
        AssetPlugin::default(),
        plugin,
    ))
    .expose_to_mods::<Health>()
    .insert_resource(ModFailurePolicy::Always(FailureAction::DisableSystem));
    app.finish();
    app.cleanup();
    app
}

/// All of a mod's calls in a frame share `fuel_per_frame`: a call that
/// finds it used up runs out of fuel, saying why; the next frame has it
/// all again.
#[test]
fn a_mods_calls_share_the_frames_fuel() {
    const BURN: &str = r#"
        fn burn(q: Query<&Health>) {
            let mut n: u64 = 0;
            for i in 0..100u64 { n = n + i; }
            info!("{}", n);
        }
        fn again(q: Query<&Health>) {
            let mut n: u64 = 0;
            for i in 0..100u64 { n = n + i; }
            info!("{}", n);
        }
        pub fn plugin(app: &mut App) { app.add_systems(Update, (burn, again).chain()); }
    "#;
    // Each call alone (about 4,200, with its overflow checks) fits; the two
    // together don't.
    let mut app = game_with(OxeonPlugin {
        fuel_per_frame: Some(6000),
        ..Default::default()
    });
    load_source(&mut app, BURN);
    let failed: Vec<ModFailure> = next_reports(&mut app)
        .into_iter()
        .filter_map(|r| match r {
            ModReport::Failed(f) => Some(f),
            _ => None,
        })
        .collect();
    let used = failed
        .iter()
        .map(|f| (f.system.as_str(), f.kind))
        .collect::<Vec<_>>();
    assert_eq!(used, [("again", ModFailureKind::OutOfFuel)], "{failed:?}");
    assert!(
        failed[0]
            .error
            .contains("the mod used up its fuel for this frame (6000"),
        "{failed:?}"
    );
    // The next frame, `burn` gets the frame's fuel again.
    drain_logs(&mut app);
    app.update();
    assert_eq!(drain_logs(&mut app).len(), 1);
    // Without a frame budget, both run.
    let mut app = game_with(OxeonPlugin {
        fuel_per_frame: None,
        ..Default::default()
    });
    load_source(&mut app, BURN);
    let reports = next_reports(&mut app);
    assert!(
        !reports.iter().any(|r| matches!(r, ModReport::Failed(_))),
        "{reports:?}"
    );
}

/// A call that runs past `call_time_limit` fails as `TimedOut`, however
/// much fuel it had.
#[test]
fn a_call_that_takes_too_long_times_out() {
    let mut app = game_with(OxeonPlugin {
        runtime: oxeon_runtime::RuntimeConfig {
            fuel_per_instance: u64::MAX / 64,
            call_time_limit: Some(Duration::from_millis(50)),
            ..Default::default()
        },
        fuel_per_frame: None,
        ..Default::default()
    });
    load_source(
        &mut app,
        "fn spin() { loop {} }\npub fn plugin(app: &mut App) { app.add_systems(Update, spin); }",
    );
    let reports = next_reports(&mut app);
    assert!(
        reports.iter().any(|r| matches!(r, ModReport::Failed(f)
            if f.kind == ModFailureKind::TimedOut
                && f.error == "the call took longer than its time limit (50ms)")),
        "{reports:?}"
    );
}

/// A mod compiled ahead of time (`oxeon build --bindings`) loads from its
/// `.wasm` without the compiler, and runs as its source does.
#[test]
fn precompiled_mods_run() {
    let dir = std::env::temp_dir().join(format!("oxeon-aot-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("mods")).unwrap();
    let mut app = game(dir.to_str().unwrap());
    let prelude = app
        .world()
        .resource::<oxeon::OxeonBindings>()
        .prelude
        .clone();
    let source =
        std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/mods/regen.ox"))
            .unwrap();
    let compiled = oxeon_compiler::compile_with_prelude(&source, &prelude).unwrap();
    std::fs::write(
        dir.join("mods/regen.wasm"),
        oxeon_compiler::metadata::embed(&compiled, &prelude),
    )
    .unwrap();
    let e = app
        .world_mut()
        .spawn((Health(10.0), Regen { per_sec: 2.0 }))
        .id();
    load(&mut app, "mods/regen.wasm");
    let before = health(&app, e);
    assert!(before > 10.0, "the mod ran: {before}");
    app.update();
    assert!((health(&app, e) - before - 0.2).abs() < 1e-4);
    std::fs::remove_dir_all(&dir).ok();
}

/// Metadata claiming `ResMut<Health>` (tampered with: code generation
/// refuses `Res` of a component) gets no rows: the system fails, saying
/// why, and no entity's `Health` is read or changed, the host's hidden
/// ones included. Without the check it got every entity with `Health`,
/// with none of a query's filters.
#[test]
fn tampered_res_of_a_component_reaches_no_entity() {
    use oxeon_compiler::SystemParam;
    let dir = std::env::temp_dir().join(format!("oxeon-res-component-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("mods")).unwrap();
    let mut app = game(dir.to_str().unwrap());
    let prelude = app
        .world()
        .resource::<oxeon::OxeonBindings>()
        .prelude
        .clone();
    let source = "fn touch(q: Query<&Health>) {}\n\
                  fn hit(mut r: ResMut<Score>) { r.changed = 99; }\n\
                  pub fn plugin(app: &mut App) { app.add_systems(Update, (touch, hit)); }";
    let mut compiled = oxeon_compiler::compile_with_prelude(source, &prelude).unwrap();
    let hit = compiled
        .systems
        .iter_mut()
        .find(|s| s.name.ends_with("hit"))
        .unwrap();
    hit.params = vec![SystemParam::Res {
        ty: "Health".to_owned(),
        mutable: true,
    }];
    std::fs::write(
        dir.join("mods/hit.wasm"),
        oxeon_compiler::metadata::embed(&compiled, &prelude),
    )
    .unwrap();
    let open = app.world_mut().spawn(Health(5.0)).id();
    let hidden = app
        .world_mut()
        .spawn((Health(7.0), oxeon::HiddenFromMods))
        .id();
    load(&mut app, "mods/hit.wasm");
    app.update();
    assert_eq!(health(&app, open), 5.0);
    assert_eq!(health(&app, hidden), 7.0);
    assert_eq!(app.world().resource::<Score>().changed, 0);
    let reports: Vec<ModReport> = app
        .world_mut()
        .resource_mut::<bevy_ecs::message::Messages<ModReport>>()
        .drain()
        .collect();
    assert!(
        reports.iter().any(|r| matches!(r, ModReport::Failed(f)
            if f.error.contains("`Health` is one of the game's components, not a resource"))),
        "{reports:?}"
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// A mod package's module (`oxeon build` in a package with `kind =
/// "mod"`) holds its dependencies' code: here another mod's, whose
/// functions it calls and whose component it spawns and queries. The game
/// loads the one module. The dependency's `plugin`, added by the mod's
/// (`app.add_plugins(common::plugin)`), adds its `Startup` system, as a
/// Rust plugin adding another does; a
/// system of the dependency that no `plugin` adds isn't a system of the mod.
#[test]
fn a_mods_dependencies_run_in_its_module() {
    let dir = std::env::temp_dir().join(format!("oxeon-mod-deps-{}", std::process::id()));
    let write = |path: &str, text: &str| {
        let path = dir.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    write(
        "common/src/lib.ox",
        "#[derive(Component)]\npub struct Boost {\n    pub per_sec: f32,\n}\n\n\
         pub fn amount(per_sec: f32, dt: f32) -> f32 {\n    per_sec * dt\n}\n\n\
         fn boost(mut commands: Commands) {\n    commands.spawn(Boost { per_sec: 2.0 });\n}\n\n\
         pub fn unused(mut q: Query<&mut Health>) {\n    for mut h in &mut q {\n        h.0 = -100.0;\n    }\n}\n\n\
         pub fn plugin(app: &mut App) {\n    app.add_systems(Startup, boost);\n}\n",
    );
    write(
        "heal/src/lib.ox",
        "use common::{amount, Boost};\n\n\
         fn heal(time: Res<Time>, boosts: Query<&Boost>, mut q: Query<&mut Health>) {\n    for b in &boosts {\n        for mut h in &mut q {\n            h.0 += amount(b.per_sec, time.delta_secs());\n        }\n    }\n}\n\n\
         pub fn plugin(app: &mut App) {\n    app.add_plugins(common::plugin);\n    app.add_systems(Update, heal);\n}\n",
    );
    let mut app = game(dir.to_str().unwrap());
    let prelude = app
        .world()
        .resource::<oxeon::OxeonBindings>()
        .prelude
        .clone();
    use oxeon_compiler::sources::{Crate, Disk, load as load_crates};
    let mut heal = Crate::new("heal", dir.join("heal/src/lib.ox"));
    heal.deps = vec![("common".to_owned(), 1)];
    let program = load_crates(
        &[heal, Crate::new("common", dir.join("common/src/lib.ox"))],
        &Disk,
    );
    let options = oxeon_compiler::Options {
        target: oxeon_compiler::Target::Mod,
        ..Default::default()
    };
    let compiled = oxeon_compiler::compile_program_with(&program, &prelude, &options)
        .unwrap_or_else(|e| panic!("{e:?}"));
    let mut systems: Vec<(&str, Option<&str>)> = compiled
        .systems
        .iter()
        .map(|s| (s.name.rsplit("::").next().unwrap(), s.schedule.as_deref()))
        .collect();
    systems.sort();
    assert_eq!(
        systems,
        [("boost", Some("Startup")), ("heal", Some("Update"))]
    );
    assert!(
        compiled.warnings.is_empty(),
        "{:?}",
        compiled
            .warnings
            .iter()
            .map(|w| &w.message)
            .collect::<Vec<_>>()
    );
    std::fs::write(
        dir.join("heal.wasm"),
        oxeon_compiler::metadata::embed(&compiled, &prelude),
    )
    .unwrap();
    let e = app.world_mut().spawn(Health(1.0)).id();
    load(&mut app, "heal.wasm");
    let before = health(&app, e);
    assert!(before > 1.0, "the mod ran: {before}");
    app.update();
    let after = health(&app, e);
    assert!((after - before - 0.2).abs() < 1e-4, "{before} -> {after}");
    std::fs::remove_dir_all(&dir).ok();
}

/// A dependency's `plugin` that adds a function both as an observer and to
/// a schedule is refused, as the mod's own would be.
#[test]
fn a_dependencys_double_registration_is_refused() {
    let dir = std::env::temp_dir().join(format!("oxeon-mod-deps-double-{}", std::process::id()));
    let write = |path: &str, text: &str| {
        let path = dir.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    write(
        "common/src/lib.ox",
        "fn f(q: Query<&Health>) {}\n\n\
         pub fn plugin(app: &mut App) {\n    app.add_observer(f);\n    app.add_systems(Update, f);\n}\n",
    );
    write(
        "heal/src/lib.ox",
        "pub fn plugin(app: &mut App) {\n    common::plugin(app);\n}\n",
    );
    let app = game(dir.to_str().unwrap());
    let prelude = app
        .world()
        .resource::<oxeon::OxeonBindings>()
        .prelude
        .clone();
    use oxeon_compiler::sources::{Crate, Disk, load as load_crates};
    let mut heal = Crate::new("heal", dir.join("heal/src/lib.ox"));
    heal.deps = vec![("common".to_owned(), 1)];
    let program = load_crates(
        &[heal, Crate::new("common", dir.join("common/src/lib.ox"))],
        &Disk,
    );
    let options = oxeon_compiler::Options {
        target: oxeon_compiler::Target::Mod,
        ..Default::default()
    };
    let result = oxeon_compiler::compile_program_with(&program, &prelude, &options);
    std::fs::remove_dir_all(&dir).ok();
    let errors = result.err().expect("the double registration is refused");
    assert!(
        errors
            .iter()
            .any(|e| e.message == "`f` is added both as an observer and to a schedule"),
        "{:?}",
        errors.iter().map(|e| &e.message).collect::<Vec<_>>()
    );
}

/// Systems in a module (`s::tick`, or `double` imported from it) and
/// systems added by a function `plugin` calls with the `App`
/// (`setup(app)`) run, in the order asked for, as in a Rust Bevy app.
#[test]
fn systems_in_modules_and_helpers_run() {
    let mut app = game("tests");
    let e = app.world_mut().spawn(Health(1.0)).id();
    load_source(
        &mut app,
        "use s::double;\n\nmod s {\n    use super::*;\n\n    \
         pub fn tick(mut q: Query<&mut Health>) {\n        for mut h in &mut q {\n            h.0 += 1.0;\n        }\n    }\n\n    \
         pub fn double(mut q: Query<&mut Health>) {\n        for mut h in &mut q {\n            h.0 *= 2.0;\n        }\n    }\n}\n\n\
         fn tick(mut q: Query<&mut Health>) {\n    for mut h in &mut q {\n        h.0 -= 100.0;\n    }\n}\n\n\
         fn setup(app: &mut App) {\n    app.add_systems(Update, double.after(s::tick));\n}\n\n\
         pub fn plugin(app: &mut App) {\n    app.add_systems(Update, s::tick);\n    setup(app);\n}\n",
    );
    match &next_reports(&mut app)[..] {
        [ModReport::Loaded { systems, notes, .. }] => {
            // (The root's `tick` is listed, in no schedule: it doesn't run.)
            assert_eq!(systems, &["s::tick", "s::double", "tick"]);
            // The root's own `tick` isn't `s::tick`.
            let wont_run: Vec<&String> = notes.iter().filter(|n| n.contains("won't run")).collect();
            assert_eq!(wont_run.len(), 1, "{notes:?}");
            assert!(
                wont_run[0].contains("`tick` is a system, but `plugin` doesn't add it"),
                "{notes:?}"
            );
        }
        r => panic!("{r:?}"),
    }
    let before = health(&app, e);
    app.update();
    assert_eq!(health(&app, e), (before + 1.0) * 2.0);
}

/// Systems named by any path run as a bare name would: a module path,
/// `self::`, `crate::`, `super::` from a helper in a module, a `use`d name
/// (renamed, or `use`d in `plugin`'s body), in tuples, and ordered by the
/// same paths.
#[test]
fn systems_added_by_any_path_run() {
    let mut app = game("tests");
    let e = app.world_mut().spawn(Health(1.0)).id();
    load_source(
        &mut app,
        "mod s {\n    use super::*;\n\n    \
         pub fn add(mut q: Query<&mut Health>) {\n        for mut h in &mut q {\n            h.0 += 1.0;\n        }\n    }\n\n    \
         pub fn double(mut q: Query<&mut Health>) {\n        for mut h in &mut q {\n            h.0 *= 2.0;\n        }\n    }\n\n    \
         pub mod inner {\n        use super::super::*;\n\n        \
         pub fn ten(mut q: Query<&mut Health>) {\n            for mut h in &mut q {\n                h.0 += 10.0;\n            }\n        }\n\n        \
         pub fn setup(app: &mut App) {\n            app.add_systems(Update, super::super::less.after(super::double));\n        }\n    }\n}\n\n\
         fn triple(mut q: Query<&mut Health>) {\n    for mut h in &mut q {\n        h.0 *= 3.0;\n    }\n}\n\n\
         fn less(mut q: Query<&mut Health>) {\n    for mut h in &mut q {\n        h.0 -= 1.0;\n    }\n}\n\n\
         use s::inner::ten as bonus;\n\n\
         pub fn plugin(app: &mut App) {\n    use s::add;\n    \
         app.add_systems(Startup, (bonus, crate::triple).chain());\n    \
         app.add_systems(Update, (add, self::s::double.after(crate::s::add)));\n    \
         s::inner::setup(app);\n}\n",
    );
    match &next_reports(&mut app)[..] {
        [ModReport::Loaded { systems, notes, .. }] => {
            let mut systems = systems.clone();
            systems.sort();
            assert_eq!(
                systems,
                ["less", "s::add", "s::double", "s::inner::ten", "triple"],
                "{notes:?}"
            );
            assert!(!notes.iter().any(|n| n.contains("won't run")), "{notes:?}");
        }
        r => panic!("{r:?}"),
    }
    let before = health(&app, e);
    app.update();
    assert_eq!(health(&app, e), (before + 1.0) * 2.0 - 1.0, "from {before}");
}

/// A mod that names the operating system (`std::env` here) doesn't
/// compile: the compiler refuses it where it's named, before the runtime
/// would refuse the module.
#[test]
fn mods_are_refused_the_operating_system() {
    let mut app = game("tests");
    load_source(
        &mut app,
        "fn heal(mut q: Query<&mut Health>) {\n    let bonus = std::env::var(\"BONUS\").map(|v| v.len()).unwrap_or(0);\n    for mut h in &mut q { h.0 += bonus as f32; }\n}\npub fn plugin(app: &mut App) { app.add_systems(Update, heal); }",
    );
    match &next_reports(&mut app)[..] {
        [ModReport::CompileFailed { errors, .. }] => {
            assert!(
                errors[0].contains(
                    "`std::env` isn't available to mods: they reach the game only through its systems"
                ),
                "{errors:?}"
            );
        }
        other => panic!("{other:?}"),
    }
}

/// A path to what the game doesn't have (`use bevy::prelude::Nope;`, or
/// `bevy::prelude::Gone::new()` in a body) is an error in the mod, as
/// `rustc` gives one in the game; what it has, and Bevy's modules and
/// functions the compiler knows, resolve as before.
#[test]
fn paths_to_what_the_game_doesnt_have_are_errors() {
    let mut app = game("tests");
    load_source(
        &mut app,
        "use bevy::prelude::*;\nuse bevy::prelude::Nope;\nuse bevy::nothing::Here;\n\n\
         fn heal(mut q: Query<&mut Health>) {\n    let b = bevy::prelude::Gone::new();\n    \
         let c = bevy::math::Vec3::ZERO;\n    for mut h in &mut q {\n        h.0 += c.x;\n    }\n}\n",
    );
    match &next_reports(&mut app)[..] {
        [ModReport::CompileFailed { errors, .. }] => assert_eq!(
            errors,
            &[
                "playground/heal.ox:2:5: error[E0432]: unresolved import `bevy::prelude::Nope`",
                "playground/heal.ox:3:5: error[E0432]: unresolved import `bevy::nothing::Here`",
                "playground/heal.ox:6:28: error: cannot find `Gone` in `bevy`: the game doesn't expose it\n  note: a mod sees the game's API: Bevy's types it uses, and its own (its `oxeon-bindings.ox`)",
            ]
        ),
        other => panic!("{other:#?}"),
    }
    // Without them, it loads.
    load_source(
        &mut app,
        "use bevy::prelude::*;\nuse bevy::math::Vec3;\n\n\
         fn heal(mut q: Query<&mut Health>) {\n    let c = Vec3::ZERO;\n    for mut h in &mut q {\n        h.0 += c.x;\n    }\n}\n",
    );
    assert!(
        matches!(&next_reports(&mut app)[..], [ModReport::Loaded { .. }]),
        "it loads"
    );
}

/// The editor's calls (`oxeon_editor`) are the editor's to give: a game's
/// mod importing them is refused when it loads, and nothing of it runs.
#[test]
fn a_mod_making_editor_calls_is_refused_in_a_game() {
    let mut app = game("tests");
    load_source(
        &mut app,
        r#"
        #[editor]
        fn __editor_call(addr: usize, len: usize) -> u32;
        fn ask() {
            let request = "{\"call\":\"log.list\"}";
            info!("{}", __editor_call(request.as_ptr() as usize, request.len()));
        }
        pub fn plugin(app: &mut App) {
            app.add_systems(Update, ask);
        }
        "#,
    );
    let reports = next_reports(&mut app);
    let text = format!("{reports:?}");
    assert!(
        text.contains("oxeon_editor::call") && text.contains("only the editor gives its plugins"),
        "{text}"
    );
    assert!(
        !reports
            .iter()
            .any(|r| matches!(r, ModReport::Loaded { .. })),
        "{text}"
    );
}

/// Plugins `plugin` reaches every way Bevy's `App` does: a unit struct
/// and a struct with fields implementing `Plugin` (`add_plugins`), a
/// function (`add_plugins(common::plugin)`), tuples of these, a helper
/// whose `App` isn't its first parameter, and an associated function
/// (`Self::more(app)`). [`twin`] is the same code as Rust.
const PLUGINS: &str = r#"
#[derive(Resource)]
struct Count(u32);

fn a() {}
fn b() {}
fn c(count: Res<Count>, mut q: Query<&mut Health>) {
    for mut h in &mut q {
        h.0 += count.0 as f32;
    }
}
fn d() {}
fn e() {}
fn f() {}
fn spawn() {}

struct Spawning;

impl Plugin for Spawning {
    fn build(&self, app: &mut App) {
        app.add_systems(Startup, spawn);
        Self::more(app);
    }
}

impl Spawning {
    fn more(app: &mut App) {
        app.add_systems(Update, b);
    }
}

struct Counted {
    n: u32,
}

impl Plugin for Counted {
    fn build(&self, app: &mut App) {
        with_count(self.n, app);
    }
}

fn with_count(n: u32, app: &mut App) {
    app.insert_resource(Count(n)).add_systems(Update, c);
}

mod common {
    use super::*;

    pub fn plugin(app: &mut App) {
        app.add_systems(Update, d);
    }
}

fn last(app: &mut App) {
    app.add_systems(Update, f);
}

pub fn plugin(app: &mut App) {
    app.add_systems(Update, a)
        .add_plugins(Spawning)
        .add_plugins((Counted { n: 2 }, common::plugin));
    app.add_plugins(last);
    app.add_systems(Update, e);
}
"#;

/// [`PLUGINS`] as Rust: what Bevy's `App` makes of it.
#[allow(unused)]
mod twin {
    use super::Health;
    use bevy_app::prelude::*;
    use bevy_ecs::prelude::*;

    #[derive(Resource)]
    struct Count(u32);

    fn a() {}
    fn b() {}
    fn c(count: Res<Count>, mut q: Query<&mut Health>) {
        for mut h in &mut q {
            h.0 += count.0 as f32;
        }
    }
    fn d() {}
    fn e() {}
    fn f() {}
    fn spawn() {}

    struct Spawning;

    impl Plugin for Spawning {
        fn build(&self, app: &mut App) {
            app.add_systems(Startup, spawn);
            Self::more(app);
        }
    }

    impl Spawning {
        fn more(app: &mut App) {
            app.add_systems(Update, b);
        }
    }

    struct Counted {
        n: u32,
    }

    impl Plugin for Counted {
        fn build(&self, app: &mut App) {
            with_count(self.n, app);
        }
    }

    fn with_count(n: u32, app: &mut App) {
        app.insert_resource(Count(n)).add_systems(Update, c);
    }

    mod common {
        use super::*;

        pub fn plugin(app: &mut App) {
            app.add_systems(Update, d);
        }
    }

    fn last(app: &mut App) {
        app.add_systems(Update, f);
    }

    pub fn plugin(app: &mut App) {
        app.add_systems(Update, a)
            .add_plugins(Spawning)
            .add_plugins((Counted { n: 2 }, common::plugin));
        app.add_plugins(last);
        app.add_systems(Update, e);
    }

    /// The name of the system whose type is `ty`.
    pub fn name(ty: std::any::TypeId) -> &'static str {
        use bevy_ecs::system::{IntoSystem, System};
        fn type_of<M>(s: impl IntoSystem<(), (), M>) -> std::any::TypeId {
            IntoSystem::into_system(s).system_type()
        }
        let all = [
            ("a", type_of(a)),
            ("b", type_of(b)),
            ("c", type_of(c)),
            ("d", type_of(d)),
            ("e", type_of(e)),
            ("f", type_of(f)),
            ("spawn", type_of(spawn)),
        ];
        all.iter().find(|(_, t)| *t == ty).map_or("?", |(n, _)| n)
    }
}

/// Each schedule's systems in the order they were added (a schedule's
/// systems are kept in a slot map, in the order added), named by
/// [`twin::name`] (Bevy names systems only with its `debug` feature).
fn bevy_systems(app: &mut App) -> Vec<(String, Vec<String>)> {
    use bevy_app::{Startup, Update};
    use bevy_ecs::schedule::{ScheduleLabel, Schedules};
    let mut out = Vec::new();
    let labels: [(&str, bevy_ecs::intern::Interned<dyn ScheduleLabel>); 2] =
        [("Startup", Startup.intern()), ("Update", Update.intern())];
    for (name, label) in labels {
        let schedules = app.world().resource::<Schedules>();
        let Some(schedule) = schedules.get(label) else {
            continue;
        };
        let names = schedule
            .graph()
            .systems
            .iter()
            .map(|(_, s, _)| twin::name(s.system_type()).to_owned())
            .collect();
        out.push((name.to_owned(), names));
    }
    out
}

/// What each form of [`PLUGINS`] adds, in the order Bevy adds it: `build`
/// runs inside `add_plugins`, before what follows the call, and a tuple's
/// plugins in order. The mod's systems are listed as the Rust app's.
#[test]
fn plugins_reached_every_way_add_bevys_systems_in_order() {
    let mut rust = App::new();
    twin::plugin(&mut rust);
    let expected = bevy_systems(&mut rust);
    assert_eq!(
        expected,
        [
            ("Startup".to_owned(), vec!["spawn".to_owned()]),
            (
                "Update".to_owned(),
                ["a", "b", "c", "d", "f", "e"].map(str::to_owned).to_vec()
            ),
        ]
    );

    let compiled = compile_mod(PLUGINS)
        .unwrap_or_else(|e| panic!("{:?}", e.iter().map(|e| &e.message).collect::<Vec<_>>()));
    assert!(
        compiled.warnings.is_empty(),
        "{:?}",
        compiled
            .warnings
            .iter()
            .map(|w| &w.message)
            .collect::<Vec<_>>()
    );
    let mut got: Vec<(String, Vec<String>)> = Vec::new();
    for (schedule, _) in &expected {
        let names = compiled
            .systems
            .iter()
            .filter(|s| s.schedule.as_deref() == Some(schedule))
            .map(|s| s.name.rsplit("::").next().unwrap().to_owned())
            .collect();
        got.push((schedule.clone(), names));
    }
    assert_eq!(got, expected);
}

/// `source` compiled as [`game`] compiles a mod.
fn compile_mod(source: &str) -> Result<oxeon_compiler::Compiled, Vec<oxeon_compiler::Diagnostic>> {
    let prelude = game("tests")
        .world()
        .resource::<oxeon::OxeonBindings>()
        .prelude
        .clone();
    let options = oxeon_compiler::Options {
        target: oxeon_compiler::Target::Mod,
        ..Default::default()
    };
    oxeon_compiler::compile_with_options(source, &prelude, &options)
}

/// [`PLUGINS`] in the game: `Counted`'s `build` ran (inside `add_plugins`,
/// from a tuple), inserting its resource, and its system runs each frame.
#[test]
fn a_plugins_build_runs_when_added() {
    let mut app = game("tests");
    let e = app.world_mut().spawn(Health(1.0)).id();
    load_source(&mut app, PLUGINS);
    match &next_reports(&mut app)[..] {
        [ModReport::Loaded { notes, .. }] => assert!(notes.is_empty(), "{notes:?}"),
        r => panic!("{r:?}"),
    }
    let before = health(&app, e);
    app.update();
    assert_eq!(health(&app, e), before + 2.0);
}

/// Plugins chosen when `plugin` runs can't be followed: each is refused,
/// naming it, so a mod never compiles while its systems are lost in
/// silence. The `App`'s own methods called by path add nothing of the
/// mod's and are fine.
#[test]
fn plugins_that_cant_be_followed_are_named() {
    let source = r#"
fn a(q: Query<&Health>) {}

struct Spawning;

impl Plugin for Spawning {
    fn build(&self, app: &mut App) {
        app.add_systems(Update, a);
    }
}

fn through_dyn(app: &mut App, p: &dyn Plugin) {
    p.build(app);
}

fn generic<P: Plugin>(app: &mut App, p: P) {
    app.add_plugins(p);
}

pub fn plugin(app: &mut App) {
    through_dyn(app, &Spawning);
    generic(app, Spawning);
    let f: fn(&mut App) = |app: &mut App| {};
    app.add_plugins(f);
    let g = |app: &mut App| {};
    g(app);
    App::add_observer(app, a);
}
"#;
    let errors = compile_mod(source).err().expect("refused");
    let errors: Vec<String> = errors
        .iter()
        .map(|e| e.render_plain("m.ox", source))
        .collect();
    assert_eq!(errors.len(), 5, "{errors:#?}");
    for (error, what) in errors.iter().zip([
        "`build` on a `&dyn Plugin`, given the `App`,",
        "`add_plugins` with a `P`",
        "`add_plugins` with a `fn(&mut App)`",
        "`g`, given the `App`,",
        "`add_observer`, given the `App`,",
    ]) {
        assert!(error.contains(what), "{what} in {error}");
        assert!(error.contains("can't be followed"), "{error}");
    }
    let ok = r#"
#[derive(Resource)]
struct Points(u32);
pub fn plugin(app: &mut App) {
    App::insert_resource(app, Points(0));
}
"#;
    let compiled = compile_mod(ok)
        .unwrap_or_else(|e| panic!("{:?}", e.iter().map(|e| &e.message).collect::<Vec<_>>()));
    assert!(compiled.warnings.is_empty(), "{:?}", compiled.warnings);
}

/// A plugin added twice is refused, as Bevy panics ("plugin was already
/// added in application"), keyed as Bevy keys it, by the whole type:
/// `Wrapper<u32>` and `Wrapper<bool>` are two plugins. A plugin whose
/// `is_unique` returns `false` can be added again; one whose `is_unique`
/// isn't a constant `false` is taken as unique, and the error says so.
#[test]
fn a_plugin_added_twice_is_refused() {
    let source = r#"
fn a(q: Query<&Health>) {}
struct Spawning;
impl Plugin for Spawning {
    fn build(&self, app: &mut App) {
        app.add_systems(Update, a);
    }
}
pub fn plugin(app: &mut App) {
    app.add_plugins(Spawning);
    app.add_plugins((Spawning,));
}
"#;
    let errors = compile_mod(source).err().expect("refused");
    assert!(
        errors.iter().any(|e| e.message
            == "`Spawning` is added twice: Bevy refuses a plugin already added (`plugin was already added in application`)"),
        "{:?}",
        errors.iter().map(|e| &e.message).collect::<Vec<_>>()
    );

    let fine = r#"
fn a(q: Query<&Health>) {}
fn b(q: Query<&Health>) {}
struct Wrapper<T>(T);
impl<T> Plugin for Wrapper<T> {
    fn build(&self, app: &mut App) {
        app.add_systems(Update, a);
    }
}
struct Again;
impl Plugin for Again {
    fn build(&self, app: &mut App) {
        app.add_systems(Update, b);
    }
    fn is_unique(&self) -> bool {
        false
    }
}
pub fn plugin(app: &mut App) {
    app.add_plugins((Wrapper(1u32), Wrapper(true)));
    app.add_plugins(Again);
    app.add_plugins(Again);
}
"#;
    let compiled = compile_mod(fine)
        .unwrap_or_else(|e| panic!("{:?}", e.iter().map(|e| &e.message).collect::<Vec<_>>()));
    let names: Vec<&str> = compiled
        .systems
        .iter()
        .filter(|s| s.schedule.is_some())
        .map(|s| s.name.rsplit("::").next().unwrap())
        .collect();
    assert_eq!(names, ["a", "b"]);
    // Each is built twice, but the plan registers what `build` adds once.
    let once = compiled
        .warnings
        .iter()
        .filter(|w| w.code == Some("plugin_registered_once"))
        .count();
    assert_eq!(once, 2, "{:?}", compiled.warnings);

    let unclear = r#"
fn a(q: Query<&Health>) {}
struct Maybe(bool);
impl Plugin for Maybe {
    fn build(&self, app: &mut App) {
        app.add_systems(Update, a);
    }
    fn is_unique(&self) -> bool {
        self.0
    }
}
pub fn plugin(app: &mut App) {
    app.add_plugins(Maybe(false));
    app.add_plugins(Maybe(false));
}
"#;
    let errors = compile_mod(unclear).err().expect("refused");
    assert!(
        errors
            .iter()
            .any(|e| e.message.starts_with("`Maybe` is added twice")
                && e.message.contains("`is_unique` isn't a constant `false`")),
        "{:?}",
        errors.iter().map(|e| &e.message).collect::<Vec<_>>()
    );
}

/// `add_plugins` takes plugins only: anything else is refused as rustc
/// refuses it (E0277, `Plugins` isn't implemented for it).
#[test]
fn add_plugins_takes_only_plugins() {
    let source = "pub fn plugin(app: &mut App) {\n    app.add_plugins(5u32);\n}\n";
    let errors = compile_mod(source).err().expect("refused");
    assert!(
        errors.iter().any(|e| e.code == Some("E0277")),
        "{:?}",
        errors
            .iter()
            .map(|e| (&e.code, &e.message))
            .collect::<Vec<_>>()
    );
}

/// `plugin` is read before the mod runs, so a registration under `if`,
/// `match` or a loop, or in a helper called twice, is made once whatever
/// happens when it runs (Bevy would make it each time): each such call
/// gets a warning. Those made unconditionally, once, get none.
#[test]
fn registrations_under_conditions_are_made_once_and_named() {
    let source = r#"
fn a(q: Query<&Health>) {}
fn b(q: Query<&Health>) {}
fn c(q: Query<&Health>) {}
fn d(q: Query<&Health>) {}
fn on_hit(added: On<Add<Health>>) {}
struct P;
impl Plugin for P {
    fn build(&self, app: &mut App) {}
}
fn helper(app: &mut App) {
    app.add_systems(Update, d);
}
pub fn plugin(app: &mut App) {
    app.add_systems(Startup, a);
    let fast = true;
    if fast {
        app.add_systems(Update, b);
    }
    for _ in 0..2 {
        app.add_observer(on_hit);
    }
    match 3 {
        3 => { app.add_plugins(P); }
        _ => {}
    }
    while false {
        app.add_systems(Update, c);
    }
    helper(app);
    helper(app);
}
"#;
    let compiled = compile_mod(source)
        .unwrap_or_else(|e| panic!("{:?}", e.iter().map(|e| &e.message).collect::<Vec<_>>()));
    let notes: Vec<String> = compiled
        .warnings
        .iter()
        .filter(|w| w.code == Some("plugin_registered_once"))
        .map(|w| w.message.clone())
        .collect();
    assert_eq!(
        notes,
        [
            "`add_systems` under `if` is registered once, whatever the condition",
            "`add_observer` under `for` is registered once, however often the loop runs",
            "`add_plugins` under `match` is registered once, whatever the condition",
            "`add_systems` under `while` is registered once, however often the loop runs",
            "`helper` is called again, but what it adds is registered once",
        ],
    );
}

/// A trait's default method calling another on `self` that the impl
/// overrides: the impl's method is followed, as Rust calls it (the
/// checker resolves `self.more(app)` in the default to the trait's).
#[test]
fn an_overriding_method_is_followed() {
    let source = r#"
fn a(q: Query<&Health>) {}
fn b(q: Query<&Health>) {}
fn c(q: Query<&Health>) {}
trait Setup {
    fn setup(&self, app: &mut App) {
        app.add_systems(Update, c);
        self.more(app);
    }
    fn more(&self, app: &mut App) {
        app.add_systems(Update, a);
    }
}
struct Mine;
impl Setup for Mine {
    fn more(&self, app: &mut App) {
        app.add_systems(Update, b);
    }
}
pub fn plugin(app: &mut App) {
    Mine.setup(app);
}
"#;
    let compiled = compile_mod(source)
        .unwrap_or_else(|e| panic!("{:?}", e.iter().map(|e| &e.message).collect::<Vec<_>>()));
    let names: Vec<&str> = compiled
        .systems
        .iter()
        .filter(|s| s.schedule.is_some())
        .map(|s| s.name.rsplit("::").next().unwrap())
        .collect();
    assert_eq!(names, ["c", "b"]);
}
