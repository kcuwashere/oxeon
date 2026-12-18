//! The first thin step, end to end: attach to a headless game over BRP with
//! the companion, and read an entity from the command line.

use std::net::{SocketAddr, TcpListener};
use std::time::Duration;

use bevy_app::{App, ScheduleRunnerPlugin, TaskPoolPlugin, Update};
use bevy_ecs::prelude::*;
use bevy_reflect::Reflect;
use oxeon_editor::{ApiError, ArgKind, ArgSpec, CommandSpec, Editor, EditorGrant, Plugin};
use oxeon_editor_companion::{CompanionAddress, OxeonEditorCompanion, StableId};
use oxeon_editor_protocol::auth;
use serde_json::{Value, json};

const TOKEN: &str = "attach-test-token-42";
const SCORE: &str = "attach::Score";
const SECRET: &str = "attach::Secret";

#[derive(Component, Reflect)]
#[reflect(Component)]
struct Score(u32);

#[derive(Component, Reflect)]
#[reflect(Component)]
struct Badge(u32);

const BADGE: &str = "attach::Badge";

/// The game's own system: every frame, each badge is 3 again (as physics or
/// animation write over what the editor writes).
fn keep_badges(mut badges: Query<&mut Badge>) {
    for mut badge in &mut badges {
        if badge.0 != 3 {
            badge.0 = 3;
        }
    }
}

#[derive(Component, Reflect)]
#[reflect(Component)]
struct Place {
    x: f32,
    at: [u32; 2],
}

const PLACE: &str = "attach::Place";

/// A component the game changes in two of its fields every frame, and
/// notices when the editor sets back an old value of one.
#[derive(Component, Reflect)]
#[reflect(Component)]
struct Ticker {
    /// The editor's field.
    a: u32,
    /// The game's: the frame count.
    n: u32,
    last: u32,
    regressed: bool,
}

const TICKER: &str = "attach::Ticker";

fn tick(mut tickers: Query<&mut Ticker>) {
    for mut t in &mut tickers {
        if t.n < t.last {
            t.regressed = true;
        }
        t.last = t.n + 1;
        t.n += 1;
    }
}

/// A mortal: the game despawns it when it holds 99.
#[derive(Component, Reflect)]
#[reflect(Component)]
struct Mortal(u32);

fn reap(mut commands: Commands, mortals: Query<(Entity, &Mortal)>) {
    for (entity, mortal) in &mortals {
        if mortal.0 == 99 {
            commands.entity(entity).despawn();
        }
    }
}

/// A component the game doesn't register for reflection.
#[derive(Component)]
struct Secret;

/// A lure: the game gives an entity that gets one an item, held by an
/// unreflected relationship of the game's that despawns with its target
/// (`linked_spawn`), named `Lured`.
#[derive(Component, Reflect)]
#[reflect(Component)]
struct Lure(u32);

#[derive(Component)]
#[relationship(relationship_target = Holds)]
struct HeldBy(Entity);

#[derive(Component)]
#[relationship_target(relationship = HeldBy, linked_spawn)]
struct Holds(Vec<Entity>);

fn lure(mut commands: Commands, lured: Query<Entity, Added<Lure>>) {
    for entity in &lured {
        commands.spawn((Name::new("Lured"), HeldBy(entity)));
    }
}

/// The headless game: a player with a stable id, an entity without one,
/// and a stable id given twice.
struct Game {
    addr: SocketAddr,
    /// The second entity, as Bevy displays it.
    other: String,
}

fn start_game() -> Game {
    start_limited_game(|companion| companion)
}

/// [`start_game`], with the companion's limits set by `limit`.
fn start_limited_game(
    limit: impl FnOnce(OxeonEditorCompanion) -> OxeonEditorCompanion + Send + 'static,
) -> Game {
    start_game_every(Duration::from_millis(2), limit)
}

/// [`start_limited_game`], running a frame every `period` (BRP answers
/// between frames).
fn start_game_every(
    period: Duration,
    limit: impl FnOnce(OxeonEditorCompanion) -> OxeonEditorCompanion + Send + 'static,
) -> Game {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut app = App::new();
        app.add_plugins((
            TaskPoolPlugin::default(),
            ScheduleRunnerPlugin::run_loop(period),
            limit(
                OxeonEditorCompanion::default()
                    .with_port(0)
                    .with_token(TOKEN),
            ),
        ));
        app.register_type::<Name>()
            .register_type::<ChildOf>()
            .register_type::<Score>()
            .register_type::<Badge>()
            .register_type::<Place>()
            .register_type::<Ticker>()
            .register_type::<Mortal>()
            .register_type::<Lure>()
            .add_systems(Update, (keep_badges, tick, reap, lure));
        let world = app.world_mut();
        world.spawn((
            Score(7),
            Badge(3),
            Place { x: 0.5, at: [1, 2] },
            StableId("player".into()),
        ));
        world.spawn((
            StableId("ticker".into()),
            Ticker {
                a: 0,
                n: 0,
                last: 0,
                regressed: false,
            },
        ));
        world.spawn((Mortal(1), StableId("mortal".into())));
        let other = world.spawn((Score(1), Secret)).id();
        world.spawn(StableId("twin".into()));
        world.spawn(StableId("twin".into()));
        // A named parent and child, for `world.entities`.
        let level = world
            .spawn((Name::new("Level"), StableId("level".into())))
            .id();
        world.spawn((Name::new("Door"), ChildOf(level)));
        app.finish();
        app.cleanup();
        let addr = app.world().resource::<CompanionAddress>().0;
        tx.send(Game {
            addr,
            other: other.to_string(),
        })
        .unwrap();
        app.run();
    });
    rx.recv_timeout(Duration::from_secs(30)).unwrap()
}

fn attached() -> (Editor, Game) {
    attach_to(start_game())
}

fn attach_to(game: Game) -> (Editor, Game) {
    let mut editor = Editor::new();
    let session = editor
        .run_line(&format!(":attach {} {TOKEN}", game.addr))
        .unwrap();
    assert_eq!(session["id"], json!(1));
    assert_eq!(session["state"], json!("attached"));
    assert_eq!(session["bevy"], json!("0.20"));
    (editor, game)
}

fn code(result: Result<Value, ApiError>) -> String {
    match result {
        Ok(value) => panic!("expected an error, got {value}"),
        Err(error) => error.code,
    }
}

#[test]
fn reads_an_entity_by_stable_id() {
    let (mut editor, _game) = attached();
    let player = editor.run_line("get #player").unwrap();
    assert_eq!(player["id"], json!("player"));
    assert_eq!(player["components"][SCORE], json!(7));
    assert_eq!(
        player["components"]["oxeon_editor_companion::StableId"],
        json!("player")
    );
    assert!(player["entity"].is_u64(), "{player}");
}

#[test]
fn reads_an_entity_as_bevy_displays_it() {
    let (mut editor, game) = attached();
    let other = editor
        .run_line(&format!("core.get {}", game.other))
        .unwrap();
    assert_eq!(other["components"][SCORE], json!(1));
    // Not registered for reflection: listed, not failed.
    assert!(other["skipped"][SECRET].is_string(), "{other}");
    assert!(other.get("id").is_none(), "{other}");
    // One component, by its short name.
    let score = editor
        .run_line(&format!("get {} Score", game.other))
        .unwrap();
    assert_eq!(score["components"], json!({ SCORE: 1 }));
    let full = editor
        .run_line(&format!("get {} {SCORE}", game.other))
        .unwrap();
    assert_eq!(full, score);
}

/// `world.entities`' rows by name or stable id.
fn row<'a>(rows: &'a Value, key: &str, value: &str) -> &'a Value {
    rows.as_array()
        .unwrap()
        .iter()
        .find(|row| row[key] == value)
        .unwrap_or_else(|| panic!("no {key} {value}: {rows}"))
}

#[test]
fn lists_every_entity_with_its_name_and_parent() {
    let (mut editor, game) = attached();
    let rows = editor.run_line("entities").unwrap();
    let message = editor
        .call_json(json!({ "call": "world.entities", "session": 1 }))
        .unwrap();
    assert_eq!(rows, message);
    assert_eq!(rows["truncated"], json!(0), "{rows}");
    let rows = rows["rows"].clone();
    let list = rows.as_array().unwrap();
    // Every entity, by index, as Bevy displays them.
    let order: Vec<(u32, u32)> = list
        .iter()
        .map(|row| {
            let entity = Entity::from_bits(row["entity"].as_u64().unwrap());
            (entity.index_u32(), entity.generation().to_bits())
        })
        .collect();
    let mut sorted = order.clone();
    sorted.sort();
    assert_eq!(order, sorted);
    assert!(list.len() >= 8, "{rows}");
    // Bevy's observers and registered systems (BRP's methods) are left
    // out. Its resources are too where the game registers `IsResource`,
    // which this one, without Bevy's default plugins, doesn't.
    for row in list {
        let entity = editor
            .run_line(&format!("get {}", row["display"].as_str().unwrap()))
            .unwrap();
        for path in [
            "bevy_ecs::observer::distributed_storage::Observer",
            "bevy_ecs::system::system_registry::SystemIdMarker",
        ] {
            assert!(
                entity["components"].get(path).is_none() && entity["skipped"].get(path).is_none(),
                "{path}: {entity}"
            );
        }
    }

    let level = row(&rows, "name", "Level");
    assert_eq!(level["id"], json!("level"));
    assert!(level.get("parent").is_none(), "{level}");
    let door = row(&rows, "name", "Door");
    assert_eq!(door["parent"], level["entity"]);
    assert!(door.get("id").is_none(), "{door}");
    let player = row(&rows, "id", "player");
    assert!(player.get("name").is_none(), "{player}");
    // An entity with none of the three is listed with its entity alone.
    for row in list {
        let entity = Entity::from_bits(row["entity"].as_u64().unwrap());
        assert_eq!(row["display"], json!(entity.to_string()));
    }
    let other = row(&rows, "display", &game.other);
    assert_eq!(other.as_object().unwrap().len(), 2, "{other}");
}

#[test]
fn hidden_types_are_left_out_of_the_entities() {
    let (mut editor, _game) = attach_to(start_limited_game(|c| {
        c.hide_type_path("bevy_ecs::name::Name")
    }));
    let rows = editor.run_line("entities").unwrap()["rows"].clone();
    assert!(
        rows.as_array()
            .unwrap()
            .iter()
            .all(|row| row.get("name").is_none()),
        "{rows}"
    );
    let level = row(&rows, "id", "level");
    let door = rows
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row.get("parent").is_some())
        .unwrap();
    assert_eq!(door["parent"], level["entity"]);

    let (mut editor, _game) = attach_to(start_limited_game(|c| c.hide_component::<ChildOf>()));
    let rows = editor.run_line("entities").unwrap()["rows"].clone();
    assert!(
        rows.as_array()
            .unwrap()
            .iter()
            .all(|row| row.get("parent").is_none()),
        "{rows}"
    );
    assert_eq!(row(&rows, "name", "Door")["name"], json!("Door"));
    assert_eq!(row(&rows, "name", "Level")["id"], json!("level"));
}

#[test]
fn the_same_call_as_a_message() {
    let (mut editor, _game) = attached();
    let from_line = editor.run_line("get #player").unwrap();
    let from_message = editor
        .call_json(json!({
            "call": "world.get",
            "session": 1,
            "entity": { "id": "player" },
        }))
        .unwrap();
    assert_eq!(from_line, from_message);
    let sessions = editor.call_json(json!({ "call": "session.list" })).unwrap();
    assert_eq!(sessions[0]["id"], json!(1));
}

#[test]
fn errors_have_codes() {
    let (mut editor, game) = attached();
    assert_eq!(code(editor.run_line("get #nobody")), "no_entity");
    assert_eq!(code(editor.run_line("get 999999v0")), "no_entity");
    assert_eq!(code(editor.run_line("get #twin")), "ambiguous_id");
    assert_eq!(code(editor.run_line("get")), "bad_argument");
    assert_eq!(code(editor.run_line("get player")), "bad_argument");
    assert_eq!(code(editor.run_line("frobnicate")), "unknown_command");
    assert_eq!(code(editor.run_line("get \"#player")), "bad_argument");
    let wrong_token = format!("attach {} wrong", game.addr);
    let refused = editor.run_line(&wrong_token).unwrap_err();
    assert_eq!(refused.code, "refused");
    // Unsigned (the game signs with a token the editor hasn't): it may
    // be another program's.
    assert!(
        refused
            .message
            .contains("or another program holds the game's port"),
        "{}",
        refused.message
    );
    assert_eq!(
        code(editor.run_line("attach 10.0.0.1:15702 x")),
        "not_local"
    );
    let closed = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    assert_eq!(
        code(editor.run_line(&format!("attach {closed} x"))),
        "unreachable"
    );
    // Only the session that worked is listed.
    let sessions = editor.run_line("sessions").unwrap();
    assert_eq!(sessions.as_array().unwrap().len(), 1, "{sessions}");
}

#[test]
fn detaching() {
    let (mut editor, _game) = attached();
    assert_eq!(editor.run_line("detach").unwrap(), json!({}));
    assert_eq!(editor.run_line("sessions").unwrap(), json!([]));
    assert_eq!(code(editor.run_line("get #player")), "no_session");
    assert_eq!(code(editor.run_line("detach 1")), "no_session");
}

#[test]
fn no_session_before_attaching() {
    let mut editor = Editor::new();
    assert_eq!(code(editor.run_line("get #player")), "no_session");
    assert_eq!(code(editor.run_line("detach")), "no_session");
}

#[test]
fn short_names_and_namespaces() {
    let (mut editor, _game) = attached();
    let spec = CommandSpec {
        name: "demo.get".into(),
        summary: "Another get.".into(),
        args: vec![ArgSpec::new("what", ArgKind::String)],
    };
    editor
        .register(spec, Box::new(|_, args| Ok(json!({ "demo": args }))))
        .unwrap();
    // Two commands named `get`: the short name stays the core's.
    assert!(editor.run_line("get #player").is_ok());
    // Two others of one name: ambiguous.
    for name in ["demo.thing", "other.thing"] {
        let spec = CommandSpec {
            name: name.into(),
            summary: String::new(),
            args: Vec::new(),
        };
        editor
            .register(spec, Box::new(|_, _| Ok(json!(1))))
            .unwrap();
    }
    let error = editor.run_line("thing").unwrap_err();
    assert_eq!(error.code, "ambiguous_command");
    assert!(error.message.contains("demo.thing") && error.message.contains("other.thing"));
    assert!(editor.run_line("core.get #player").is_ok());
    assert_eq!(
        editor.run_line("demo.get \"a b\"").unwrap(),
        json!({ "demo": ["a b"] })
    );
    // Names are checked, and the first registration stays.
    let taken = CommandSpec {
        name: "demo.get".into(),
        summary: String::new(),
        args: vec![],
    };
    let error = editor
        .register(taken, Box::new(|_, _| Ok(Value::Null)))
        .unwrap_err();
    assert_eq!(error.code, "taken");
    for bad in ["get", "Demo.get", "demo.", "demo.get.more", "1demo.get"] {
        let spec = CommandSpec {
            name: bad.into(),
            summary: String::new(),
            args: vec![],
        };
        let error = editor
            .register(spec, Box::new(|_, _| Ok(Value::Null)))
            .unwrap_err();
        assert_eq!(error.code, "bad_name", "{bad}");
    }
    let help = editor.run_line("help").unwrap();
    let names: Vec<_> = help
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["name"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(
        names,
        [
            "core.attach",
            "core.back",
            "core.detach",
            "core.entities",
            "core.get",
            "core.help",
            "core.hide",
            "core.inspect",
            "core.install",
            "core.keep",
            "core.log",
            "core.move",
            "core.panels",
            "core.plugins",
            "core.replay",
            "core.replay_end",
            "core.resource",
            "core.revert",
            "core.revert_all",
            "core.scene",
            "core.select",
            "core.sessions",
            "core.set",
            "core.set_resource",
            "core.show",
            "core.step",
            "core.theme",
            "core.timing",
            "core.uninstall",
            "demo.get",
            "demo.thing",
            "other.thing",
        ]
    );
}

#[test]
fn a_forbidden_answer_hints_at_the_address() {
    // Something else on the port, refusing like a companion that doesn't
    // take this Host: the code stays `incompatible`, the message says why.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        use std::io::{Read, Write};
        let (mut stream, _) = listener.accept().unwrap();
        let mut buf = [0; 4096];
        let _ = stream.read(&mut buf);
        let _ = stream
            .write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
    });
    let error = Editor::new()
        .attach(&addr.to_string(), TOKEN)
        .expect_err("a 403 doesn't attach");
    assert_eq!(error.code, "incompatible");
    assert!(error.message.contains("403"), "{}", error.message);
    assert!(
        error.message.contains("may not be the companion's"),
        "{}",
        error.message
    );
}

#[test]
fn the_games_time_per_frame() {
    let (mut editor, _game) = attached();
    let start = std::time::Instant::now();
    let timing = loop {
        let timing = editor.run_line("timing").unwrap();
        if timing["frames"].as_u64().unwrap() > 0 {
            break timing;
        }
        assert!(start.elapsed() < Duration::from_secs(30), "{timing}");
        std::thread::sleep(Duration::from_millis(10));
    };
    assert!(timing["frame_us"].as_u64().unwrap() > 0, "{timing}");
    assert!(timing["remote_us"].is_u64(), "{timing}");
    let message = editor
        .call_json(json!({ "call": "session.timing", "session": 1 }))
        .unwrap();
    assert!(
        message["frames"].as_u64() >= timing["frames"].as_u64(),
        "{message}"
    );
    assert_eq!(
        code(editor.call_json(json!({ "call": "session.timing", "session": 9 }))),
        "no_session"
    );
}

#[test]
fn the_games_limits() {
    let (mut editor, _game) = attach_to(start_limited_game(|c| {
        c.read_only().hide_component::<Badge>()
    }));
    let sessions = editor.run_line("sessions").unwrap();
    assert_eq!(sessions[0]["read_only"], json!(true));
    let player = editor.run_line("get #player").unwrap();
    assert_eq!(player["components"][SCORE], json!(7), "{player}");
    assert!(player["components"].get(BADGE).is_none(), "{player}");
    assert!(player["skipped"].get(BADGE).is_none(), "{player}");
    assert_eq!(
        code(editor.run_line(&format!("get #player {BADGE}"))),
        "hidden"
    );
    // Reading and timing are allowed in a read-only game.
    assert!(editor.run_line("timing").is_ok());

    let (mut editor, _game) = attached();
    let sessions = editor.run_line("sessions").unwrap();
    assert_eq!(sessions[0]["read_only"], json!(false));
    let player = editor.run_line("get #player").unwrap();
    assert_eq!(player["components"][BADGE], json!(3), "{player}");
}

#[test]
fn an_edit_and_its_revert() {
    let (mut editor, _game) = attached();
    let entry = editor.run_line("set #player Score 9").unwrap();
    assert_eq!(entry["n"], json!(1));
    assert_eq!(entry["id"], json!("player"));
    assert_eq!(entry["component"], json!(SCORE));
    assert_eq!(entry["old"], json!(7));
    assert_eq!(entry["new"], json!(9));
    assert_eq!(entry["state"], json!("applied"));
    assert!(entry.get("field").is_none(), "{entry}");
    let player = editor.run_line("get #player Score").unwrap();
    assert_eq!(player["components"][SCORE], json!(9));
    assert_eq!(editor.run_line("log").unwrap(), json!([entry]));

    let reverted = editor.run_line("revert 1").unwrap();
    assert_eq!(reverted["state"], json!("reverted"));
    let player = editor.run_line("get #player Score").unwrap();
    assert_eq!(player["components"][SCORE], json!(7));
    assert_eq!(code(editor.run_line("revert 1")), "reverted");
    assert_eq!(code(editor.run_line("revert 2")), "no_edit");
    assert_eq!(code(editor.run_line("revert 0")), "no_edit");
}

#[test]
fn an_edit_of_a_field() {
    let (mut editor, game) = attached();
    let entry = editor.run_line("set #player Place.at.1 5").unwrap();
    assert_eq!(entry["field"], json!("at.1"));
    assert_eq!((&entry["old"], &entry["new"]), (&json!(2), &json!(5)));
    assert_eq!(entry["state"], json!("applied"));
    // An integer for an `f32` is applied: `1` is `1.0`.
    let x = editor.run_line("set #player Place.x 1").unwrap();
    assert_eq!(x["state"], json!("applied"), "{x}");
    let place = editor.run_line("get #player Place").unwrap();
    assert_eq!(
        place["components"][PLACE],
        json!({ "x": 1.0, "at": [1, 5] })
    );
    assert_eq!(code(editor.run_line("set #player Place.y 1")), "no_field");
    assert_eq!(
        code(editor.run_line("set #player Place.at.2 1")),
        "no_field"
    );
    // The other entity has no `Place`; entries name it by its bits alone.
    assert_eq!(
        code(editor.run_line(&format!("set {} Place.x 1", game.other))),
        "bad_argument"
    );
    let other = editor
        .run_line(&format!("set {} Score 4", game.other))
        .unwrap();
    assert!(other.get("id").is_none(), "{other}");
    assert_eq!(other["n"], json!(3));

    // The same call as a message.
    let message = editor
        .call_json(json!({
            "call": "world.set", "session": 1, "entity": { "id": "player" },
            "component": PLACE, "field": "x", "value": 0.25,
        }))
        .unwrap();
    assert_eq!(
        (&message["old"], &message["new"]),
        (&json!(1.0), &json!(0.25))
    );
    assert_eq!(
        code(editor.call_json(json!({
            "call": "world.set", "session": 1, "entity": { "id": "player" },
            "component": "attach::Nothing", "value": 0,
        }))),
        "no_component"
    );
    let log = editor.call_json(json!({ "call": "log.list" })).unwrap();
    assert_eq!(log["entries"].as_array().unwrap().len(), 4, "{log}");
    assert_eq!(log["truncated"], json!(0), "{log}");
    // Paged: the newest two, as a panel showing the newest reads them.
    let tail = editor
        .call_json(json!({ "call": "log.list", "offset": 2, "limit": 5 }))
        .unwrap();
    assert_eq!(
        tail["entries"],
        Value::from(log["entries"].as_array().unwrap()[2..].to_vec())
    );
    assert_eq!(tail["truncated"], json!(0));
    let first = editor
        .call_json(json!({ "call": "log.list", "limit": 1 }))
        .unwrap();
    assert_eq!(first["entries"][0], log["entries"][0]);
    assert_eq!(first["truncated"], json!(3));
}

#[test]
fn an_edit_the_game_overwrites() {
    let (mut editor, _game) = attached();
    let entry = editor.run_line("set #player Badge 8").unwrap();
    assert_eq!((&entry["old"], &entry["new"]), (&json!(3), &json!(8)));
    assert_eq!(entry["state"], json!("overwritten"));
    // Not in the game: nothing to revert, and reverting all skips it.
    assert_eq!(code(editor.run_line("revert 1")), "overwritten");
    assert_eq!(editor.run_line("revert_all").unwrap(), json!([]));
    assert_eq!(
        editor.run_line("log").unwrap()[0]["state"],
        json!("overwritten")
    );
}

#[test]
fn reverting_in_order() {
    let (mut editor, _game) = attached();
    editor.run_line("set #player Score 9").unwrap();
    editor.run_line("set #player Score 10").unwrap();
    editor.run_line("set #player Place.x 2").unwrap();
    assert_eq!(code(editor.run_line("revert 1")), "later_edit");
    let reverted = editor
        .call_json(json!({ "call": "log.revert_all" }))
        .unwrap();
    let order: Vec<&Value> = reverted
        .as_array()
        .unwrap()
        .iter()
        .map(|e| &e["n"])
        .collect();
    assert_eq!(order, [&json!(3), &json!(2), &json!(1)]);
    let player = editor.run_line("get #player Score Place").unwrap();
    assert_eq!(player["components"][SCORE], json!(7));
    assert_eq!(player["components"][PLACE]["x"], json!(0.5));
    let log = editor.run_line("log").unwrap();
    assert!(
        log.as_array()
            .unwrap()
            .iter()
            .all(|e| e["state"] == json!("reverted")),
        "{log}"
    );
}

#[test]
fn a_read_only_game_refuses_edits() {
    let (mut editor, _game) = attach_to(start_limited_game(|c| c.read_only()));
    assert_eq!(code(editor.run_line("set #player Score 9")), "read_only");
    assert_eq!(editor.run_line("log").unwrap(), json!([]));
    let player = editor.run_line("get #player Score").unwrap();
    assert_eq!(player["components"][SCORE], json!(7));
}

#[test]
fn an_edit_leaves_the_fields_the_game_changes() {
    let (mut editor, _game) = attached();
    // The game changes `n` every frame; writing the whole component back
    // would set an old `n` again. Many edits, so that frames pass between
    // the read and the write.
    for i in 1..=40 {
        let entry = editor
            .run_line(&format!("set #ticker Ticker.a {i}"))
            .unwrap();
        assert_eq!(entry["state"], json!("applied"), "{entry}");
    }
    let ticker = editor.run_line("get #ticker Ticker").unwrap();
    let ticker = &ticker["components"][TICKER];
    assert_eq!(ticker["a"], json!(40));
    assert_eq!(ticker["regressed"], json!(false), "{ticker}");
    // Reverting writes the field alone too.
    editor.run_line("revert_all").unwrap();
    let ticker = editor.run_line("get #ticker Ticker").unwrap();
    let ticker = &ticker["components"][TICKER];
    assert_eq!(ticker["a"], json!(0));
    assert_eq!(ticker["regressed"], json!(false), "{ticker}");
}

#[test]
fn an_entity_despawned_after_the_write() {
    let (mut editor, _game) = attached();
    let entry = editor.run_line("set #mortal Mortal 99").unwrap();
    assert_eq!(entry["state"], json!("overwritten"), "{entry}");
    assert_eq!(code(editor.run_line("revert 1")), "overwritten");
}

#[test]
fn a_revert_the_game_changed_since_is_refused() {
    let (mut editor, game) = attached();
    let (mut other, _) = attach_to(Game {
        addr: game.addr,
        other: game.other.clone(),
    });
    editor.run_line("set #player Place.x 3").unwrap();
    // Someone else (the game, as far as the log knows) changes it.
    other.run_line("set #player Place.x 4").unwrap();
    assert_eq!(code(editor.run_line("revert 1")), "overwritten");
    assert_eq!(
        editor.run_line("log").unwrap()[0]["state"],
        json!("overwritten")
    );
    // Nothing was written: the other value stands.
    let place = editor.run_line("get #player Place").unwrap();
    assert_eq!(place["components"][PLACE]["x"], json!(4.0));
}

#[test]
fn revert_all_skips_what_the_game_changed() {
    let (mut editor, game) = attached();
    let (mut other, _) = attach_to(Game {
        addr: game.addr,
        other: game.other.clone(),
    });
    editor.run_line("set #player Score 9").unwrap();
    editor.run_line("set #player Place.x 3").unwrap();
    other.run_line("set #player Place.x 4").unwrap();
    let changed = editor.run_line("revert_all").unwrap();
    let states: Vec<(&Value, &Value)> = changed
        .as_array()
        .unwrap()
        .iter()
        .map(|e| (&e["n"], &e["state"]))
        .collect();
    assert_eq!(
        states,
        [
            (&json!(2), &json!("overwritten")),
            (&json!(1), &json!("reverted"))
        ]
    );
    let player = editor.run_line("get #player Score Place").unwrap();
    assert_eq!(player["components"][SCORE], json!(7));
    assert_eq!(player["components"][PLACE]["x"], json!(4.0));
}

#[test]
fn a_hidden_type_cannot_be_set() {
    let (mut editor, _game) = attach_to(start_limited_game(|c| c.hide_component::<Badge>()));
    assert_eq!(
        code(editor.run_line(&format!("set #player {BADGE} 1"))),
        "hidden"
    );
    assert_eq!(editor.run_line("log").unwrap(), json!([]));
}

/// `world.spawn` of `components` in session 1.
fn spawn(components: Value) -> Value {
    json!({ "call": "world.spawn", "session": 1, "components": components })
}

/// An entity's components by bits, or the error's code.
fn get_bits(editor: &mut Editor, bits: &Value) -> Result<Value, String> {
    editor
        .call_json(json!({ "call": "world.get", "session": 1, "entity": { "entity": bits } }))
        .map(|data| data["components"].clone())
        .map_err(|e| e.code)
}

/// A spawn is an entry of the edit log; reverting it despawns the entity,
/// after the later edits of the entity are reverted.
#[test]
fn a_spawn_and_its_revert() {
    use oxeon_editor::{EditKind, Event};
    let (mut editor, _game) = attached();
    editor.take_events(usize::MAX);
    let components = json!({ SCORE: 5, PLACE: { "x": 1.5, "at": [3, 4] } });
    let entry = editor.call_json(spawn(components.clone())).unwrap();
    assert_eq!(entry["n"], json!(1));
    assert_eq!(entry["kind"], json!("spawn"));
    assert_eq!(entry["state"], json!("applied"), "{entry}");
    assert_eq!((&entry["old"], &entry["new"]), (&Value::Null, &components));
    for absent in ["id", "component", "resource", "field"] {
        assert!(entry.get(absent).is_none(), "{entry}");
    }
    let bits = entry["entity"].clone();
    let read = get_bits(&mut editor, &bits).unwrap();
    assert_eq!(read[SCORE], json!(5));
    assert_eq!(read[PLACE]["at"], json!([3, 4]));
    assert_eq!(editor.run_line("log").unwrap(), json!([entry]));
    // Spawned entities have no stable id: their spawns are live only.
    assert_eq!(code(editor.run_line("keep 1")), "no_stable_id");

    // A set's entry says it is one.
    let set = editor
        .call_json(json!({
            "call": "world.set", "session": 1, "entity": { "entity": bits },
            "component": SCORE, "value": 6,
        }))
        .unwrap();
    assert_eq!(set["kind"], json!("set"));
    assert_eq!(code(editor.run_line("revert 1")), "later_edit");
    editor.run_line("revert 2").unwrap();
    let reverted = editor.run_line("revert 1").unwrap();
    assert_eq!(reverted["state"], json!("reverted"));
    assert_eq!(get_bits(&mut editor, &bits), Err("no_entity".to_owned()));
    assert_eq!(code(editor.run_line("revert 1")), "reverted");
    assert_eq!(
        editor.take_events(usize::MAX),
        [
            Event::EditApplied {
                n: 1,
                kind: EditKind::Spawn
            },
            Event::EditApplied {
                n: 2,
                kind: EditKind::Set
            },
            Event::EditReverted {
                n: 2,
                kind: EditKind::Set
            },
            Event::EditReverted {
                n: 1,
                kind: EditKind::Spawn
            },
        ]
    );
}

/// Reverting a spawn whose entity has children is refused, nothing
/// despawned: despawning it would take them along, and they may be the
/// game's. (`ChildOf` is immutable in Bevy: an entity gets a parent as it
/// is spawned, here by a second spawn.) Once the child is gone, the revert
/// despawns the entity.
#[test]
fn a_spawn_with_children_isnt_reverted() {
    let (mut editor, _game) = attached();
    let parent = editor.call_json(spawn(json!({ SCORE: 5 }))).unwrap()["entity"].clone();
    let child = editor
        .call_json(spawn(
            json!({ "bevy_ecs::hierarchy::ChildOf": parent, SCORE: 6 }),
        ))
        .unwrap()["entity"]
        .clone();
    let error = editor.run_line("revert 1").unwrap_err();
    assert_eq!(error.code, "has_children", "{error:?}");
    assert!(error.message.contains("has children"), "{error:?}");
    assert!(get_bits(&mut editor, &parent).is_ok());
    assert_eq!(
        get_bits(&mut editor, &child).unwrap()["bevy_ecs::hierarchy::ChildOf"],
        parent
    );
    assert_eq!(
        editor.run_line("log").unwrap()[0]["state"],
        json!("applied")
    );

    editor.run_line("revert 2").unwrap();
    let reverted = editor.run_line("revert 1").unwrap();
    assert_eq!(reverted["state"], json!("reverted"));
    assert_eq!(get_bits(&mut editor, &parent), Err("no_entity".to_owned()));
}

/// Reverting a spawn the game linked an entity to, by a relationship of
/// its own the editor can't see, is refused too: despawning would take the
/// game's entity along.
#[test]
fn a_spawn_the_game_links_to_isnt_reverted() {
    let (mut editor, _game) = attached();
    let lure = editor
        .call_json(spawn(json!({ "attach::Lure": 1 })))
        .unwrap()["entity"]
        .clone();
    let error = editor.run_line("revert 1").unwrap_err();
    assert_eq!(error.code, "has_children", "{error:?}");
    assert!(get_bits(&mut editor, &lure).is_ok());
    let rows = editor.run_line("entities").unwrap()["rows"].clone();
    assert!(get_bits(&mut editor, &row(&rows, "name", "Lured")["entity"]).is_ok());
    assert_eq!(
        editor.run_line("log").unwrap()[0]["state"],
        json!("applied")
    );
}

/// `ChildOf` is spawned (a copy of a child is its sibling); what
/// `world.spawn` can't spawn is refused, and nothing is spawned or logged.
#[test]
fn what_world_spawn_refuses() {
    let (mut editor, _game) = attach_to(start_limited_game(|c| c.hide_component::<Badge>()));
    let level = editor.run_line("get #level").unwrap()["entity"].clone();
    let child = editor
        .call_json(spawn(
            json!({ "bevy_ecs::hierarchy::ChildOf": level, SCORE: 1 }),
        ))
        .unwrap();
    let read = get_bits(&mut editor, &child["entity"]).unwrap();
    assert_eq!(read["bevy_ecs::hierarchy::ChildOf"], level);

    let refused = [
        json!({}),
        json!({ "oxeon_editor_companion::StableId": "copy", SCORE: 1 }),
        json!({ oxeon_editor_protocol::INTERNAL_TYPE_PATH: null }),
        json!({ "bevy_ecs::hierarchy::Children": [level] }),
        json!({ "bevy_ecs::resource::IsResource": null }),
        json!({ "bevy_window::window::Window": {} }),
        json!({ "bevy_window::window::PrimaryWindow": {} }),
        json!({ "bevy_ecs::entity_disabling::Disabled": {} }),
        // A type the game doesn't register, and a value that isn't the type's.
        json!({ "attach::Nope": 1 }),
        json!({ SCORE: "seven" }),
    ];
    for components in refused {
        let error = editor.call_json(spawn(components.clone())).unwrap_err();
        assert_eq!(error.code, "bad_argument", "{components}: {error:?}");
    }
    let error = editor
        .call_json(spawn(json!({ "attach::Nope": 1 })))
        .unwrap_err();
    assert!(error.message.contains("attach::Nope"), "{error:?}");
    // Refused by the editor, not the game (which may not register them).
    for path in [
        "bevy_window::window::Window",
        "bevy_window::window::PrimaryWindow",
        "bevy_ecs::entity_disabling::Disabled",
    ] {
        let error = editor.call_json(spawn(json!({ path: {} }))).unwrap_err();
        let refusal = format!("`world.spawn` can't spawn `{path}`");
        assert!(error.message.contains(&refusal), "{error:?}");
    }
    assert_eq!(code(editor.call_json(spawn(json!({ BADGE: 1 })))), "hidden");
    assert_eq!(
        code(editor.call_json(json!({ "call": "world.spawn", "session": 1 }))),
        "bad_call"
    );
    let log = editor.run_line("log").unwrap();
    assert_eq!(log.as_array().unwrap().len(), 1, "{log}");
}

#[test]
fn a_read_only_game_refuses_spawns() {
    let (mut editor, _game) = attach_to(start_limited_game(|c| c.read_only()));
    assert_eq!(
        code(editor.call_json(spawn(json!({ SCORE: 1 })))),
        "read_only"
    );
    assert_eq!(editor.run_line("log").unwrap(), json!([]));
}

/// A spawn the game despawns in its next frame is overwritten, and its
/// revert despawns nothing.
#[test]
fn a_spawn_the_game_despawns() {
    let (mut editor, _game) = attached();
    let entry = editor
        .call_json(spawn(json!({ "attach::Mortal": 99 })))
        .unwrap();
    assert_eq!(entry["state"], json!("overwritten"), "{entry}");
    assert_eq!(code(editor.run_line("revert 1")), "overwritten");
}

/// The request to the game is BRP's spawn, with the components as given;
/// reverting is the companion's `oxeon.despawn_unlinked` of the entity it
/// named.
#[test]
fn a_spawns_requests() {
    let spawned = bits(7);
    let (addr, seen) = fake_game(move |method, _| match method {
        "world.spawn_entity" => Ok(json!({ "entity": spawned })),
        oxeon_editor_protocol::TIMING_METHOD => {
            static FRAMES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let frames = FRAMES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Ok(json!({ "frames": frames, "seconds": 0.0, "last": 0.0 }))
        }
        _ => Ok(json!([])),
    });
    let mut editor = Editor::new();
    editor.run_line(&format!(":attach {addr} {TOKEN}")).unwrap();
    let components = json!({ SCORE: 5 });
    let entry = editor.call_json(spawn(components.clone())).unwrap();
    assert_eq!(entry["entity"], json!(spawned));
    assert_eq!(entry["state"], json!("applied"), "{entry}");
    assert_eq!(seen.lock().unwrap()[0], json!({ "components": components }));
    seen.lock().unwrap().clear();
    editor.run_line("revert 1").unwrap();
    let seen = seen.lock().unwrap();
    assert_eq!(seen.last(), Some(&json!({ "entity": spawned })), "{seen:?}");
}

/// Replayed, a spawn spawns its entity again: a new one, which its entry
/// and the later edits of the entity name from then on.
#[test]
fn replaying_a_spawn() {
    let (mut editor, _game) = attached();
    let first = editor.call_json(spawn(json!({ SCORE: 5 }))).unwrap()["entity"].clone();
    editor
        .call_json(json!({
            "call": "world.set", "session": 1, "entity": { "entity": first },
            "component": SCORE, "value": 6,
        }))
        .unwrap();
    let replay = editor.run_line("replay").unwrap();
    assert_eq!(cursor(&replay), (vec![1, 2], 0, None), "{replay}");
    assert_eq!(get_bits(&mut editor, &first), Err("no_entity".to_owned()));

    let replay = editor.run_line("step").unwrap();
    let again = replay["current"]["entity"].clone();
    assert_ne!(again, first);
    assert_eq!(get_bits(&mut editor, &again).unwrap()[SCORE], json!(5));
    editor.run_line("step").unwrap();
    assert_eq!(get_bits(&mut editor, &again).unwrap()[SCORE], json!(6));
    let log = editor.run_line("log").unwrap();
    assert_eq!((&log[0]["entity"], &log[1]["entity"]), (&again, &again));

    editor.run_line("back").unwrap();
    editor.run_line("back").unwrap();
    assert_eq!(get_bits(&mut editor, &again), Err("no_entity".to_owned()));
    editor.run_line("replay_end").unwrap();
}

/// `world.spawn` needs `edit`.
#[test]
fn spawning_needs_edit() {
    let (mut editor, _game) = attached();
    let reader = plugin("spawn_reader", "\"read\"");
    let error = editor
        .call_json_as(&reader, spawn(json!({ SCORE: 1 })))
        .unwrap_err();
    assert_eq!(error.code, "not_granted", "{error:?}");
    let spawner = plugin("spawner", "\"edit\"");
    let entry = editor
        .call_json_as(&spawner, spawn(json!({ SCORE: 1 })))
        .unwrap();
    assert_eq!(entry["state"], json!("applied"), "{entry}");
}

/// A replay's numbers: `(edits, at, current's n)`.
fn cursor(replay: &Value) -> (Vec<u64>, u64, Option<u64>) {
    let edits = replay["edits"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n.as_u64().unwrap())
        .collect();
    (
        edits,
        replay["at"].as_u64().unwrap(),
        replay.get("current").map(|c| c["n"].as_u64().unwrap()),
    )
}

fn score_and_x(editor: &mut Editor) -> (Value, Value) {
    let player = editor.run_line("get #player Score Place").unwrap();
    (
        player["components"][SCORE].clone(),
        player["components"][PLACE]["x"].clone(),
    )
}

#[test]
fn replaying_one_edit_at_a_time() {
    let (mut editor, _game) = attached();
    assert_eq!(code(editor.run_line("step")), "no_replay");
    assert_eq!(code(editor.run_line("replay_end")), "no_replay");
    editor.run_line("set #player Score 9").unwrap();
    editor.run_line("set #player Place.x 2").unwrap();
    // Overwritten: never in the game, so not replayed.
    editor.run_line("set #player Badge 8").unwrap();
    editor.run_line("set #player Score 10").unwrap();
    editor.run_line("revert 4").unwrap();
    editor.run_line("set #player Score 11").unwrap();

    // All reverted: the game as built.
    let replay = editor.run_line("replay").unwrap();
    assert_eq!(cursor(&replay), (vec![1, 2, 5], 0, None), "{replay}");
    assert_eq!(replay["session"], json!(1));
    assert_eq!(replay["skipped"], json!([]));
    assert_eq!(score_and_x(&mut editor), (json!(7), json!(0.5)));
    assert_eq!(code(editor.run_line("back")), "at_start");
    // A replay runs alone: the game changes by its steps only.
    assert_eq!(code(editor.run_line("replay")), "replaying");
    assert_eq!(code(editor.run_line("set #player Score 1")), "replaying");
    assert_eq!(code(editor.run_line("revert 1")), "replaying");
    assert_eq!(code(editor.run_line("revert_all")), "replaying");

    let replay = editor.run_line("step").unwrap();
    assert_eq!(cursor(&replay), (vec![1, 2, 5], 1, Some(1)), "{replay}");
    assert_eq!(replay["current"]["state"], json!("applied"));
    assert_eq!(score_and_x(&mut editor), (json!(9), json!(0.5)));
    editor.run_line("step").unwrap();
    assert_eq!(score_and_x(&mut editor), (json!(9), json!(2.0)));
    let replay = editor.call_json(json!({ "call": "log.step" })).unwrap();
    assert_eq!(cursor(&replay), (vec![1, 2, 5], 3, Some(5)), "{replay}");
    assert_eq!(score_and_x(&mut editor), (json!(11), json!(2.0)));
    assert_eq!(code(editor.run_line("step")), "at_end");

    // Back, one at a time.
    let replay = editor.run_line("back").unwrap();
    assert_eq!(cursor(&replay), (vec![1, 2, 5], 2, Some(2)), "{replay}");
    assert_eq!(score_and_x(&mut editor), (json!(9), json!(2.0)));
    let log = editor.run_line("log").unwrap();
    assert_eq!(log[4]["state"], json!("reverted"));
    editor.run_line("back").unwrap();
    assert_eq!(score_and_x(&mut editor), (json!(9), json!(0.5)));
    let state = editor
        .call_json(json!({ "call": "log.replay_state" }))
        .unwrap();
    assert_eq!(cursor(&state), (vec![1, 2, 5], 1, Some(1)), "{state}");

    // Ending leaves the game as it is.
    let ended = editor.run_line("replay_end").unwrap();
    assert_eq!(cursor(&ended), (vec![1, 2, 5], 1, Some(1)));
    assert_eq!(
        editor
            .call_json(json!({ "call": "log.replay_state" }))
            .unwrap(),
        Value::Null
    );
    assert_eq!(score_and_x(&mut editor), (json!(9), json!(0.5)));
    editor.run_line("set #player Score 12").unwrap();
    editor.run_line("revert_all").unwrap();
    assert_eq!(score_and_x(&mut editor), (json!(7), json!(0.5)));
}

#[test]
fn a_replay_reports_what_the_game_changed() {
    let (mut editor, game) = attached();
    let (mut other, _) = attach_to(Game {
        addr: game.addr,
        other: game.other.clone(),
    });
    editor.run_line("set #player Score 9").unwrap();
    editor.run_line("set #player Place.x 3").unwrap();
    other.run_line("set #player Place.x 4").unwrap();
    // Edit 2 can't be reverted to start from: it's skipped, and reported.
    let replay = editor.run_line("replay").unwrap();
    assert_eq!(cursor(&replay), (vec![1], 0, None), "{replay}");
    assert_eq!(replay["skipped"][0]["n"], json!(2));
    assert_eq!(replay["skipped"][0]["code"], json!("overwritten"));
    editor.run_line("step").unwrap();
    // The game changes the current edit: stepping back reports it and goes
    // back all the same (there's nothing of it left to revert).
    other.run_line("set #player Score 5").unwrap();
    let replay = editor.run_line("back").unwrap();
    assert_eq!(cursor(&replay), (vec![], 0, None), "{replay}");
    assert_eq!(replay["skipped"][1]["n"], json!(1));
    assert_eq!(replay["skipped"][1]["code"], json!("overwritten"));
    assert_eq!(
        editor.run_line("log").unwrap()[0]["state"],
        json!("overwritten")
    );
    assert_eq!(score_and_x(&mut editor), (json!(5), json!(4.0)));
}

#[test]
fn replaying_into_the_next_run_of_the_game() {
    let (mut editor, first) = attached();
    editor.run_line("set #player Score 9").unwrap();
    // A live-only entity: nothing names it in the next run.
    editor
        .run_line(&format!("set {} Score 4", first.other))
        .unwrap();
    editor.run_line("set #mortal Mortal 5").unwrap();
    editor.run_line("set #player Place.x 2").unwrap();

    // The game runs again, attached as session 2.
    let second = start_game();
    editor
        .run_line(&format!("attach {} {TOKEN}", second.addr))
        .unwrap();
    let (mut other, _) = attach_to(Game {
        addr: second.addr,
        other: second.other.clone(),
    });
    let replay = editor.run_line("replay").unwrap();
    assert_eq!(replay["session"], json!(2));
    assert_eq!(cursor(&replay), (vec![1, 3, 4], 0, None), "{replay}");
    assert_eq!(replay["skipped"][0]["n"], json!(2));
    assert_eq!(replay["skipped"][0]["code"], json!("no_stable_id"));
    assert_eq!(score_and_x(&mut editor), (json!(7), json!(0.5)));

    let replay = editor.run_line("step").unwrap();
    assert_eq!(replay["current"]["session"], json!(2), "{replay}");
    assert_eq!(replay["current"]["state"], json!("applied"));
    assert_eq!(score_and_x(&mut editor), (json!(9), json!(0.5)));
    // The mortal is gone in this run: its edit is skipped, reported, and
    // the step applies the next one.
    other.run_line("set #mortal Mortal 99").unwrap();
    let replay = editor.run_line("step").unwrap();
    assert_eq!(cursor(&replay), (vec![1, 4], 2, Some(4)), "{replay}");
    assert_eq!(replay["skipped"][1]["n"], json!(3));
    assert_eq!(replay["skipped"][1]["code"], json!("no_entity"));
    assert_eq!(score_and_x(&mut editor), (json!(9), json!(2.0)));
    editor.run_line("back").unwrap();
    editor.run_line("back").unwrap();
    assert_eq!(score_and_x(&mut editor), (json!(7), json!(0.5)));
    editor.run_line("replay_end").unwrap();

    // The first run was left as it was.
    editor.run_line("detach 2").unwrap();
    let mut again = Editor::new();
    again
        .run_line(&format!("attach {} {TOKEN}", first.addr))
        .unwrap();
    assert_eq!(score_and_x(&mut again), (json!(9), json!(2.0)));
}

// Grants (docs/EDITOR.md, "Grants"): what each plugin may do through the
// editor, from `editor = [..]` in its `Oxeon.toml`'s `[sandbox]`.

/// A plugin, from an `Oxeon.toml` that asks for `grants`, installed with
/// them all approved.
fn plugin(name: &str, grants: &str) -> Plugin {
    let dir = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("grants-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut toml = format!("[package]\nname = \"{name}\"\nkind = \"mod\"\n\n[editor]\napi = 0\n");
    if !grants.is_empty() {
        toml += &format!("\n[sandbox]\neditor = [{grants}]\n");
    }
    std::fs::write(dir.join("Oxeon.toml"), toml).unwrap();
    let mut installer = Editor::with_config(dir.join("config"));
    let approved = grants.replace([',', '"'], " ");
    installer
        .run_line(&format!(":install \"{}\" {approved}", dir.display()))
        .unwrap();
    installer.plugin(name).unwrap()
}

fn get_player() -> Value {
    json!({ "call": "world.get", "session": 1, "entity": { "id": "player" } })
}

fn set_score(score: u32) -> Value {
    json!({
        "call": "world.set", "session": 1, "entity": { "id": "player" },
        "component": SCORE, "value": score,
    })
}

fn run(line: &str) -> Value {
    json!({ "call": "command.run", "line": line })
}

fn score(editor: &mut Editor) -> Value {
    editor.run_line("get #player Score").unwrap()["components"][SCORE].clone()
}

#[test]
fn a_plugin_without_grants_is_refused_the_game() {
    let (mut editor, _game) = attached();
    let theme = plugin("theme", "");
    assert!(theme.grants().is_empty());
    let refused = editor.call_json_as(&theme, get_player()).unwrap_err();
    assert_eq!(refused.code, "not_granted");
    for part in ["`theme`", "`read`", "`world.get`", "editor = [\"read\"]"] {
        assert!(refused.message.contains(part), "{part}: {refused}");
    }
    for call in [
        json!({ "call": "session.timing", "session": 1 }),
        json!({ "call": "world.get_resource", "session": 1, "resource": "x::R" }),
        json!({ "call": "world.entities", "session": 1 }),
        run("entities"),
        json!({ "call": "selection.get" }),
        json!({ "call": "selection.set", "session": 1, "entities": [] }),
        run("select"),
        json!({ "call": "log.list" }),
        json!({ "call": "log.replay_state" }),
        set_score(8),
        json!({ "call": "log.revert_all" }),
    ] {
        assert_eq!(
            code(editor.call_json_as(&theme, call.clone())),
            "not_granted",
            "{call}"
        );
    }
    // The sessions name the games' addresses and scene files: `read` too.
    assert_eq!(
        code(editor.call_json_as(&theme, json!({ "call": "session.list" }))),
        "not_granted"
    );
    assert_eq!(
        code(editor.call_json_as(&theme, run("sessions"))),
        "not_granted"
    );
    // What says nothing of a game needs no grant.
    assert!(
        editor
            .call_json_as(&theme, json!({ "call": "command.list" }))
            .is_ok()
    );
    // The user has every grant.
    assert_eq!(
        editor.call_json(get_player()).unwrap()["components"][SCORE],
        json!(7)
    );
}

#[test]
fn read_lets_a_plugin_read_and_not_edit() {
    let (mut editor, _game) = attached();
    let inspector = plugin("inspector", "\"read\"");
    let player = editor.call_json_as(&inspector, get_player()).unwrap();
    assert_eq!(player["components"][SCORE], json!(7));
    assert!(
        editor
            .call_json_as(
                &inspector,
                json!({ "call": "session.timing", "session": 1 })
            )
            .is_ok()
    );
    assert!(
        editor
            .call_json_as(&inspector, json!({ "call": "log.list" }))
            .is_ok()
    );
    assert!(
        editor
            .call_json_as(&inspector, json!({ "call": "session.list" }))
            .is_ok()
    );
    let refused = editor.call_json_as(&inspector, set_score(8)).unwrap_err();
    assert_eq!(refused.code, "not_granted");
    assert!(refused.message.contains("`edit`"), "{refused}");
    for call in [
        json!({ "call": "log.revert", "n": 1 }),
        json!({ "call": "log.revert_all" }),
        json!({ "call": "log.replay", "session": 1 }),
        json!({ "call": "log.step" }),
    ] {
        assert_eq!(
            code(editor.call_json_as(&inspector, call.clone())),
            "not_granted",
            "{call}"
        );
    }
    // Nothing changed, and nothing was logged.
    assert_eq!(score(&mut editor), json!(7));
    assert!(editor.log().is_empty());
}

#[test]
fn edit_lets_a_plugin_edit_and_read() {
    let (mut editor, _game) = attached();
    let mover = plugin("mover", "\"edit\"");
    assert_eq!(mover.grants(), [EditorGrant::Read, EditorGrant::Edit]);
    let entry = editor.call_json_as(&mover, set_score(8)).unwrap();
    assert_eq!(entry["state"], json!("applied"), "{entry}");
    let player = editor.call_json_as(&mover, get_player()).unwrap();
    assert_eq!(player["components"][SCORE], json!(8));
    let reverted = editor
        .call_json_as(&mover, json!({ "call": "log.revert", "n": 1 }))
        .unwrap();
    assert_eq!(reverted["state"], json!("reverted"));
    assert_eq!(score(&mut editor), json!(7));
}

/// A command a plugin runs has the plugin's grants, not the user's: no
/// command gets a plugin what a call wouldn't.
#[test]
fn a_command_has_the_grants_of_the_plugin_running_it() {
    let (mut editor, game) = attached();
    let inspector = plugin("inspector2", "\"read\"");
    let player = editor.call_json_as(&inspector, run("get #player")).unwrap();
    assert_eq!(player["components"][SCORE], json!(7));
    for line in [
        "set #player Score 9".to_owned(),
        "revert_all".to_owned(),
        "replay".to_owned(),
        format!("attach {} {TOKEN}", game.addr),
        "detach".to_owned(),
        "scene dodge.scn.ron".to_owned(),
    ] {
        assert_eq!(
            code(editor.call_json_as(&inspector, run(&line))),
            "not_granted",
            "{line}"
        );
    }
    let theme = plugin("theme2", "");
    for line in ["get #player", "log", "timing", "resource x::R"] {
        assert_eq!(
            code(editor.call_json_as(&theme, run(line))),
            "not_granted",
            "{line}"
        );
    }
    assert_eq!(score(&mut editor), json!(7));
    assert_eq!(editor.sessions().len(), 1);
    assert_eq!(editor.sessions()[0].scene, None);
}

/// Code calling for another has what both have: grants only narrow.
#[test]
fn grants_narrow_along_a_chain_of_calls() {
    let (mut editor, _game) = attached();
    let everything = plugin("everything", "\"full\"");
    let spec = CommandSpec {
        name: "test.peek".into(),
        summary: "Reads the player as a plugin with every grant.".into(),
        args: vec![],
    };
    editor
        .register(
            spec,
            Box::new(move |editor, _| editor.call_json_as(&everything, get_player())),
        )
        .unwrap();
    assert!(editor.run_line("peek").is_ok());
    let theme = plugin("theme3", "");
    let refused = editor.call_json_as(&theme, run("peek")).unwrap_err();
    assert_eq!(refused.code, "not_granted");
    assert!(refused.message.contains("`theme3`"), "{refused}");
    // The user's grants are back after a plugin's call.
    assert!(editor.run_line("peek").is_ok());
}

#[test]
fn sessions_and_the_scene_file_need_their_grants() {
    let game = start_game();
    let mut editor = Editor::new();
    let attach =
        json!({ "call": "session.attach", "address": game.addr.to_string(), "token": TOKEN });
    let reader = plugin("reader", "\"read\", \"edit\"");
    let refused = editor.call_json_as(&reader, attach.clone()).unwrap_err();
    assert_eq!(refused.code, "not_granted");
    assert!(refused.message.contains("`sessions`"), "{refused}");
    assert!(editor.sessions().is_empty());
    let host = plugin("host", "\"sessions\"");
    let session = editor.call_json_as(&host, attach).unwrap();
    assert_eq!(session["id"], json!(1));

    let scene = json!({ "call": "session.scene", "session": 1, "path": "dodge.scn.ron" });
    let refused = editor.call_json_as(&reader, scene.clone()).unwrap_err();
    assert_eq!(refused.code, "not_granted");
    assert!(refused.message.contains("`scene`"), "{refused}");
    let entry = editor.call_json_as(&reader, set_score(8)).unwrap();
    assert_eq!(entry["n"], json!(1));
    for call in [
        json!({ "call": "log.keep", "n": 1 }),
        json!({ "call": "scene.move", "session": 1, "entity": { "id": "player" } }),
    ] {
        assert_eq!(
            code(editor.call_json_as(&reader, call.clone())),
            "not_granted",
            "{call}"
        );
    }
    let keeper = plugin("keeper", "\"scene\"");
    let named = editor.call_json_as(&keeper, scene).unwrap();
    assert_eq!(named["scene"], json!("dodge.scn.ron"));

    let detach = json!({ "call": "session.detach", "session": 1 });
    assert_eq!(
        code(editor.call_json_as(&reader, detach.clone())),
        "not_granted"
    );
    assert!(editor.call_json_as(&host, detach).is_ok());
}

#[test]
fn full_is_every_grant() {
    let game = start_game();
    let mut editor = Editor::new();
    let everything = plugin("everything2", "\"full\"");
    assert_eq!(everything.grants(), EditorGrant::ALL);
    let attach =
        json!({ "call": "session.attach", "address": game.addr.to_string(), "token": TOKEN });
    for call in [
        attach,
        get_player(),
        set_score(8),
        json!({ "call": "session.scene", "session": 1, "path": "dodge.scn.ron" }),
        json!({ "call": "log.revert_all" }),
        json!({ "call": "session.detach", "session": 1 }),
    ] {
        let result = editor.call_json_as(&everything, call.clone());
        assert!(result.is_ok(), "{call}: {result:?}");
    }
}

/// A plugin's call waits at most 100 ms for the game: a slow game's answer
/// is `timed_out`, and its session stays; the user's call waits for it.
#[test]
fn a_plugins_call_to_a_slow_game_times_out() {
    let (mut editor, _game) = attach_to(start_game_every(Duration::from_millis(400), |c| c));
    let get = json!({ "call": "world.get", "session": 1, "entity": { "id": "player" } });
    let reader = Plugin::new("reader", [EditorGrant::Read]);
    let started = std::time::Instant::now();
    assert_eq!(code(editor.call_json_as(&reader, get.clone())), "timed_out");
    assert!(started.elapsed() < Duration::from_millis(300));
    let sessions = editor.call_json(json!({ "call": "session.list" })).unwrap();
    assert_eq!(sessions[0]["state"], json!("attached"));
    assert!(editor.call_json(get).is_ok());
}

/// The user's command waits for the game within one time in all, however
/// many requests it makes (`:get` makes several): a game answering each
/// in time but slowly can't hold the window's frame for each in turn.
/// Past it the session is `lost`, as when one request isn't answered; the
/// next command has its own time.
#[test]
fn a_users_command_waits_for_the_game_within_one_time_in_all() {
    let (mut editor, game) = attach_to(start_game_every(Duration::from_millis(250), |c| c));
    // Each request alone is answered within 300 ms; three are not.
    editor.set_command_time(Duration::from_millis(300));
    let started = std::time::Instant::now();
    assert_eq!(code(editor.run_line("get #player")), "lost");
    assert!(
        started.elapsed() < Duration::from_millis(1500),
        "{:?}",
        started.elapsed()
    );
    let sessions = editor.call_json(json!({ "call": "session.list" })).unwrap();
    assert_eq!(sessions[0]["state"], json!("lost"));
    editor.set_command_time(Duration::from_secs(10));
    editor
        .run_line(&format!(":attach {} {TOKEN}", game.addr))
        .unwrap();
    assert!(editor.run_line("get #player").is_ok());
}

/// The core queues its events as calls change what they name, in order,
/// and the app takes them (docs/EDITOR.md, "Events"); a refused call
/// queues none.
#[test]
fn calls_queue_events_in_order() {
    use oxeon_editor::{EditKind, Event};
    let (mut editor, _game) = attached();
    editor.run_line("set #player Score 9").unwrap();
    editor.run_line("revert 1").unwrap();
    assert_eq!(code(editor.run_line("revert 1")), "reverted");
    editor.run_line("set #player Score 8").unwrap();
    editor.run_line("detach").unwrap();
    assert_eq!(
        editor.take_events(2),
        [
            Event::SessionAttached { session: 1 },
            Event::EditApplied {
                n: 1,
                kind: EditKind::Set
            },
        ]
    );
    assert_eq!(
        editor.take_events(usize::MAX),
        [
            Event::EditReverted {
                n: 1,
                kind: EditKind::Set
            },
            Event::EditApplied {
                n: 2,
                kind: EditKind::Set
            },
            Event::SessionDetached { session: 1 },
        ]
    );
    assert_eq!(editor.take_events(usize::MAX), []);
}

/// An editor attached to a game that answers the hello and then goes
/// away: the next request to it loses the session.
fn attached_to_a_game_that_goes() -> Editor {
    attached_to_a_game_that_goes_from().0
}

/// [`attached_to_a_game_that_goes`], and the game's address.
fn attached_to_a_game_that_goes_from() -> (Editor, SocketAddr) {
    use std::io::{Read, Write};
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let game = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut request = vec![0; 4096];
        let _ = stream.read(&mut request).unwrap();
        let body = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "result": { "protocol": oxeon_editor_protocol::PROTOCOL, "bevy": "0.20" },
        })
        .to_string();
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n{}Connection: close\r\n\r\n{body}",
            body.len(),
            signature(&request, &body),
        )
        .unwrap();
        // The listener closes here: the game is gone.
    });
    let mut editor = Editor::new();
    editor.run_line(&format!(":attach {addr} {TOKEN}")).unwrap();
    game.join().unwrap();
    (editor, addr)
}

/// The header signing `body` with [`TOKEN`] as the answer to `request`,
/// as the companion signs its answers (a game's, in a test's fake game).
fn signature(request: &[u8], body: &str) -> String {
    let request = String::from_utf8_lossy(request);
    let nonce = request
        .split("\r\n")
        .find_map(|line| line.strip_prefix("Authorization: "))
        .and_then(auth::RequestAuth::parse)
        .expect("a signed request")
        .nonce;
    let value = auth::answer_authorization(TOKEN, &nonce, 200, body.as_bytes());
    format!("{}: {value}\r\n", auth::ANSWER_HEADER)
}

/// A lost session's `core.session_lost` is queued once.
#[test]
fn a_lost_session_queues_its_event_once() {
    use oxeon_editor::Event;
    let mut editor = attached_to_a_game_that_goes();
    assert_eq!(code(editor.run_line("get #player")), "lost");
    assert_eq!(code(editor.run_line("get #player")), "lost");
    assert_eq!(
        editor.take_events(usize::MAX),
        [
            Event::SessionAttached { session: 1 },
            Event::SessionLost { session: 1 },
        ]
    );
}

/// A lost session keeps its selection (only detaching clears it): reading
/// the selected entity is `lost`, as any read of the session is.
#[test]
fn a_lost_session_keeps_its_selection() {
    use oxeon_editor::Event;
    let mut editor = attached_to_a_game_that_goes();
    let selected = json!({ "session": 1, "entities": [5], "truncated": 0 });
    // Selecting sends nothing to the game.
    assert_eq!(
        editor
            .call_json(json!({ "call": "selection.set", "session": 1, "entities": [5] }))
            .unwrap(),
        selected
    );
    let read = json!({ "call": "world.get", "session": 1, "entity": { "entity": 5 } });
    assert_eq!(code(editor.call_json(read.clone())), "lost");
    assert_eq!(
        editor
            .call_json(json!({ "call": "selection.get" }))
            .unwrap(),
        selected
    );
    assert_eq!(code(editor.call_json(read)), "lost");
    assert_eq!(
        editor.take_events(usize::MAX),
        [
            Event::SessionAttached { session: 1 },
            Event::SelectionChanged,
            Event::SessionLost { session: 1 },
        ]
    );
}

/// While the app delivers events, a plugin's call that would make one (a
/// write to a game, attaching, detaching; also from a command it runs) is
/// refused (`in_event`), so observers can't feed each other edits; reads
/// go on, the user's calls too, and after it everything does.
#[test]
fn calls_making_events_are_refused_while_events_are_delivered() {
    let (mut editor, _game) = attached();
    let all = Plugin::new(
        "all",
        [EditorGrant::Read, EditorGrant::Edit, EditorGrant::Sessions],
    );
    editor.take_events(usize::MAX);
    editor.set_delivering(true);
    for call in [
        set_score(3),
        json!({ "call": "session.detach", "session": 1 }),
        json!({ "call": "session.attach", "address": "127.0.0.1:1", "token": "t" }),
        run("set #player Score 4"),
    ] {
        let refused = editor.call_json_as(&all, call.clone()).unwrap_err();
        assert_eq!(refused.code, "in_event", "{call}: {refused}");
        assert!(refused.message.contains("plugin `all`"), "{refused}");
    }
    assert!(editor.call_json_as(&all, get_player()).is_ok());
    assert_eq!(score(&mut editor), json!(7));
    assert_eq!(editor.take_events(usize::MAX), []);
    editor.run_line("set #player Score 5").unwrap();
    editor.set_delivering(false);
    editor.call_json_as(&all, set_score(6)).unwrap();
    assert_eq!(score(&mut editor), json!(6));
    assert_eq!(editor.take_events(usize::MAX).len(), 2);
}

/// The refusal comes before the call reads the game, so it can't depend on
/// the game's answer: a read that fails first (an unknown or ambiguous
/// entity, a session that isn't, or, on a slow machine, a game that doesn't
/// answer a plugin's read in time, `timed_out`) would hide it, and the
/// plugin would take the refusal for a failure worth retrying.
#[test]
fn a_call_making_events_is_refused_before_it_reads_the_game() {
    let (mut editor, _game) = attached();
    let all = Plugin::new(
        "all",
        [
            EditorGrant::Read,
            EditorGrant::Edit,
            EditorGrant::Sessions,
            EditorGrant::Scene,
        ],
    );
    editor.take_events(usize::MAX);
    editor.set_delivering(true);
    let set = |session: u32, id: &str| json!({ "call": "world.set", "session": session, "entity": { "id": id }, "component": "Score", "value": 1 });
    for call in [
        set(1, "nobody"),
        set(1, "twin"),
        set(9, "player"),
        json!({ "call": "log.revert", "n": 1 }),
        json!({ "call": "log.replay", "session": 1 }),
        json!({ "call": "scene.move", "session": 1, "entity": { "id": "nobody" } }),
        json!({ "call": "session.detach", "session": 9 }),
        run("set #nobody Score 4"),
        // `:select #id` asks the game for the id first.
        run("select #nobody"),
    ] {
        let refused = editor.call_json_as(&all, call.clone()).unwrap_err();
        assert_eq!(refused.code, "in_event", "{call}: {refused}");
    }
    // Reads still go to the game, and a replay's end changes nothing.
    assert_eq!(
        code(editor.call_json_as(
            &all,
            json!({ "call": "world.get", "session": 1, "entity": { "id": "nobody" } })
        )),
        "no_entity"
    );
    assert_eq!(
        code(editor.call_json_as(&all, json!({ "call": "log.replay_end" }))),
        "no_replay"
    );
    editor.set_delivering(false);
    assert_eq!(
        code(editor.call_json_as(&all, set(1, "nobody"))),
        "no_entity"
    );
}

/// A server on a loopback port that answers every connection with
/// `answer` and keeps what each request sent.
fn not_a_companion(answer: &'static [u8]) -> (String, std::sync::mpsc::Receiver<Vec<u8>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let (sender, received) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        use std::io::{Read, Write};
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
            let mut request = Vec::new();
            let mut buf = [0; 4096];
            while let Ok(n @ 1..) = stream.read(&mut buf) {
                request.extend_from_slice(&buf[..n]);
                if request.windows(4).any(|w| w == b"\r\n\r\n") {
                    break;
                }
            }
            let _ = sender.send(request);
            let _ = stream.write_all(answer);
        }
    });
    (addr, received)
}

#[test]
fn a_token_that_isnt_printable_ascii_is_refused_before_connecting() {
    // A plugin with only `sessions` must not write its own bytes to a
    // local service: a line break in the token would end the header.
    let (addr, received) = not_a_companion(b"HTTP/1.1 401 Unauthorized\r\n\r\n");
    let attacker = plugin("token-checker", "\"sessions\"");
    let long = "x".repeat(257);
    for token in [
        "x\r\n\r\nGET /admin HTTP/1.1\r\nHost: localhost\r\n\r\n",
        "with space",
        "",
        "tab\there",
        "é-not-ascii",
        long.as_str(),
    ] {
        let mut editor = Editor::new();
        let call = json!({ "call": "session.attach", "address": addr, "token": token });
        let error = editor.call_json_as(&attacker, call).expect_err(token);
        assert_eq!(error.code, "bad_argument", "{token:?}: {}", error.message);
        assert!(!error.message.contains(token) || token.is_empty());
        let error = editor
            .run_line(&format!(":attach {addr} \"{token}\""))
            .expect_err(token);
        assert_eq!(error.code, "bad_argument", "{token:?}");
    }
    assert!(
        received.recv_timeout(Duration::from_millis(300)).is_err(),
        "nothing connects"
    );
    // The longest token taken, of every printable character but the space.
    let printable: String = ('!'..='~').cycle().take(256).collect();
    let error = Editor::new().attach(&addr, &printable).unwrap_err();
    assert_eq!(error.code, "refused");
    let request = received.recv().unwrap();
    let request = String::from_utf8(request).unwrap();
    // Signed with it, without it.
    assert!(
        request.contains("\r\nAuthorization: Oxeon-HMAC nonce="),
        "{request}"
    );
    assert!(!request.contains(&printable), "{request}");
}

#[test]
fn what_a_server_that_isnt_a_companion_answers_is_kept_from_the_caller() {
    for answer in [
        &b"HTTP/1.1 200 OK\r\n\r\n{\"jsonrpc\":\"2.0\",\"id\":1,\"error\":{\"code\":1,\"message\":\"SECRET\"}}"[..],
        b"HTTP/1.1 200 OK\r\n\r\n{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"protocol\":\"SECRET\"}}",
        b"HTTP/1.1 200 OK\r\n\r\n{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"protocol\":0,\"bevy\":\"SECRET\"}}",
        b"HTTP/1.1 200 OK\r\n\r\nSECRET is not JSON",
        b"HTTP/1.1 500 SECRET\r\n\r\nSECRET",
        b"SECRET, not HTTP\r\n\r\n",
    ] {
        let (addr, _) = not_a_companion(answer);
        let error = Editor::new().attach(&addr, TOKEN).unwrap_err();
        // An answer without the game's signature isn't read at all.
        let expected = if answer.starts_with(b"HTTP/1.1 200") {
            "not_the_game"
        } else {
            "incompatible"
        };
        assert!(
            error.code == expected || error.code == "unreachable",
            "{error:?}"
        );
        assert!(!error.message.contains("SECRET"), "{}", error.message);
    }
}

#[test]
fn only_a_scene_file_can_be_named() {
    let (mut editor, _game) = attached();
    for path in ["/etc/passwd", "/dev/zero", "level.ron", ".scn"] {
        assert_eq!(
            code(editor.run_line(&format!(":scene \"{path}\""))),
            "bad_argument",
            "{path}"
        );
    }
    editor.run_line(":scene level.scn.ron").unwrap();
    editor.run_line(":scene level.scn").unwrap();
}

/// A game that isn't one: a server answering the hello, and every other
/// request with `answer(method, params)` (`Err((code, message))` for a BRP
/// error). Each request it gets is kept in the returned list.
fn fake_game(
    answer: impl Fn(&str, &Value) -> Result<Value, (i64, String)> + Send + 'static,
) -> (SocketAddr, std::sync::Arc<std::sync::Mutex<Vec<Value>>>) {
    use std::io::{BufRead, BufReader, Read, Write};
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let requests = seen.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else { return };
            let mut reader = BufReader::new(stream);
            let mut length = 0;
            let mut head = String::new();
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 {
                    break;
                }
                head += &line;
                if let Some((name, value)) = line.split_once(':')
                    && name.eq_ignore_ascii_case("content-length")
                {
                    length = value.trim().parse().unwrap();
                }
                if line == "\r\n" {
                    break;
                }
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            let request: Value = serde_json::from_slice(&body).unwrap();
            let method = request["method"].as_str().unwrap();
            let reply = if method == oxeon_editor_protocol::HELLO_METHOD {
                json!({ "result": { "protocol": oxeon_editor_protocol::PROTOCOL, "bevy": "0.20" } })
            } else {
                requests.lock().unwrap().push(request["params"].clone());
                match answer(method, &request["params"]) {
                    Ok(result) => json!({ "result": result }),
                    Err((code, message)) => {
                        json!({ "error": { "code": code, "message": message } })
                    }
                }
            };
            let mut reply = reply;
            reply["jsonrpc"] = json!("2.0");
            reply["id"] = json!(1);
            let reply = reply.to_string();
            let mut stream = reader.into_inner();
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n{}Connection: close\r\n\r\n{reply}",
                reply.len(),
                signature(head.as_bytes(), &reply),
            );
        }
    });
    (addr, seen)
}

/// An entity's bits as Bevy 0.20 keeps them, from its index (generation 0).
fn bits(index: u32) -> u64 {
    u64::from(index ^ u32::MAX)
}

/// A BRP that takes a type it doesn't register as an error (Bevy's
/// `strict` queries do, and a game without Bevy's default plugins may not
/// register `IsResource`): `world.entities` asks again without
/// `IsResource`, keeping the companion's `Internal`, and only a game that
/// refuses that too (an older companion's) is asked without a filter.
#[test]
fn entities_without_bevys_filter_when_the_game_refuses_it() {
    let internal = oxeon_editor_protocol::INTERNAL_TYPE_PATH;
    for refused in ["bevy_ecs::resource::IsResource", internal] {
        let (addr, seen) = fake_game(move |_, params| {
            let without = params["filter"]["without"].as_array().cloned();
            let names = |path: &str| without.iter().flatten().any(|p| p == path);
            if names("bevy_ecs::resource::IsResource") || names(refused) {
                return Err((
                    -23402,
                    format!("Component `{refused}` isn't registered or used in the world"),
                ));
            }
            Ok(json!([
                { "entity": bits(1), "components": { "bevy_ecs::name::Name": "Door", "bevy_ecs::hierarchy::ChildOf": bits(0) } },
                { "entity": bits(0), "components": { "bevy_ecs::name::Name": "Level" } },
            ]))
        });
        let mut editor = Editor::new();
        editor.run_line(&format!(":attach {addr} {TOKEN}")).unwrap();
        let entities = editor.run_line("entities").unwrap();
        assert_eq!(
            entities,
            json!({ "rows": [
                { "entity": bits(0), "display": "0v0", "name": "Level" },
                { "entity": bits(1), "display": "1v0", "name": "Door", "parent": bits(0) },
            ], "truncated": 0 })
        );
        let seen = seen.lock().unwrap();
        let filters: Vec<&Value> = seen.iter().map(|q| &q["filter"]).collect();
        let mut want = vec![
            json!({ "without": ["bevy_ecs::resource::IsResource", internal] }),
            json!({ "without": [internal] }),
        ];
        if refused == internal {
            want.push(Value::Null);
        }
        assert_eq!(filters, want.iter().collect::<Vec<_>>(), "{refused}");
    }
}

/// `world.entities` reads at most `MAX_ENTITY_ROWS` rows, the lowest
/// indices, a page at a time, and counts the rest in `truncated`.
#[test]
fn entities_stop_at_the_row_cap() {
    use oxeon_editor::{MAX_ENTITY_ROWS, MAX_PAGE};
    let extra = 3;
    let (addr, _) = fake_game(move |_, _| {
        // Highest index first: the cap keeps the lowest, not the first given.
        Ok((0..(MAX_ENTITY_ROWS + extra) as u32)
            .rev()
            .map(|i| json!({ "entity": bits(i), "components": {} }))
            .collect())
    });
    let mut editor = Editor::new();
    editor.run_line(&format!(":attach {addr} {TOKEN}")).unwrap();
    let mut page = |offset: usize| {
        editor
            .call_json(
                json!({ "call": "world.entities", "session": 1, "offset": offset, "limit": MAX_PAGE }),
            )
            .unwrap()
    };
    let first = page(0);
    assert_eq!(
        first["truncated"],
        json!(MAX_ENTITY_ROWS - MAX_PAGE + extra)
    );
    let rows = first["rows"].as_array().unwrap();
    assert_eq!(rows.len(), MAX_PAGE);
    assert_eq!(rows[0]["display"], json!("0v0"));
    // The last row the editor reads, then the rest only counted.
    let last = page(MAX_ENTITY_ROWS - 1);
    assert_eq!(last["truncated"], json!(extra));
    assert_eq!(
        last["rows"],
        json!([{ "entity": bits(MAX_ENTITY_ROWS as u32 - 1), "display": format!("{}v0", MAX_ENTITY_ROWS - 1) }])
    );
    assert_eq!(
        page(MAX_ENTITY_ROWS),
        json!({ "rows": [], "truncated": extra })
    );
}

/// `world.entities`, `log.list` and `selection.get` page alike: `offset`
/// (0) and `limit` (`MAX_PAGE`, and at most it); `truncated` counts what
/// comes after the page.
#[test]
fn long_lists_come_in_pages() {
    use oxeon_editor::MAX_PAGE;
    let total = 1_200u32;
    let (addr, _) = fake_game(move |_, _| {
        Ok((0..total)
            .map(|i| json!({ "entity": bits(i), "components": {} }))
            .collect())
    });
    let mut editor = Editor::new();
    editor.run_line(&format!(":attach {addr} {TOKEN}")).unwrap();
    let mut entities = |paging: Value| {
        let mut call = json!({ "call": "world.entities", "session": 1 });
        for (k, v) in paging.as_object().unwrap() {
            call[k] = v.clone();
        }
        let answer = editor.call_json(call).unwrap();
        let rows: Vec<u64> = answer["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["entity"].as_u64().unwrap())
            .collect();
        (rows, answer["truncated"].as_u64().unwrap())
    };
    let all: Vec<u64> = (0..total).map(bits).collect();
    let max = MAX_PAGE as u64;
    // Defaults: the first page.
    assert_eq!(entities(json!({})), (all[..MAX_PAGE].to_vec(), 1_200 - max));
    // Three pages make the whole list, the last one short.
    let mut read = Vec::new();
    let mut pages = 0;
    loop {
        let (rows, truncated) = entities(json!({ "offset": read.len(), "limit": 500 }));
        read.extend(rows);
        pages += 1;
        if truncated == 0 {
            break;
        }
    }
    assert_eq!((pages, read), (3, all.clone()));
    // A limit past the most is the most; 0 gives nothing, counting the rest.
    assert_eq!(entities(json!({ "limit": 501 })).0.len(), MAX_PAGE);
    assert_eq!(entities(json!({ "limit": u64::MAX })).0.len(), MAX_PAGE);
    assert_eq!(
        entities(json!({ "offset": 7, "limit": 0 })),
        (vec![], 1_193)
    );
    assert_eq!(
        entities(json!({ "offset": 1_199, "limit": 5 })),
        (vec![all[1_199]], 0)
    );
    // At or past the end: nothing, nothing after.
    assert_eq!(entities(json!({ "offset": 1_200 })), (vec![], 0));
    assert_eq!(entities(json!({ "offset": u64::MAX })), (vec![], 0));
    // A negative offset isn't one.
    assert_eq!(
        code(editor.call_json(json!({ "call": "world.entities", "session": 1, "offset": -1 }))),
        "bad_call"
    );

    // The selection pages alike, and `selection.set` answers its first page.
    let set = editor
        .call_json(json!({ "call": "selection.set", "session": 1, "entities": all }))
        .unwrap();
    assert_eq!(set["entities"].as_array().unwrap().len(), MAX_PAGE);
    assert_eq!(set["truncated"], json!(1_200 - max));
    let last = editor
        .call_json(json!({ "call": "selection.get", "offset": 1_000, "limit": 500 }))
        .unwrap();
    assert_eq!(
        last,
        json!({ "session": 1, "entities": all[1_000..], "truncated": 0 })
    );
}

// The selection: the editor's state, of one session.

/// `:select` and `selection.set` select entities of a session, each once,
/// in order; a change queues `core.selection_changed`, the same selection
/// again nothing; detaching its session selects nothing.
#[test]
fn selecting_entities() {
    use oxeon_editor::Event;
    let (mut editor, game) = attached();
    let none = json!({ "entities": [] });
    let none_page = json!({ "entities": [], "truncated": 0 });
    assert_eq!(
        editor
            .call_json(json!({ "call": "selection.get" }))
            .unwrap(),
        none_page
    );
    editor.take_events(usize::MAX);

    let player = editor.run_line("get #player").unwrap();
    let player_bits = player["entity"].as_u64().unwrap();
    let other_bits = editor.run_line(&format!("get {}", game.other)).unwrap()["entity"]
        .as_u64()
        .unwrap();
    // `world.get` says how Bevy displays the entity.
    assert_eq!(
        player["display"],
        json!(Entity::from_bits(player_bits).to_string())
    );
    let selected = editor
        .run_line(&format!("select #player {} #player", game.other))
        .unwrap();
    let both = json!({ "session": 1, "entities": [player_bits, other_bits] });
    assert_eq!(selected, both);
    let both_page = json!({ "session": 1, "entities": [player_bits, other_bits], "truncated": 0 });
    assert_eq!(
        editor
            .call_json(json!({ "call": "selection.get" }))
            .unwrap(),
        both_page
    );
    assert_eq!(editor.take_events(usize::MAX), [Event::SelectionChanged]);
    // The same selection, as a call: nothing changes.
    let same =
        json!({ "call": "selection.set", "session": 1, "entities": [player_bits, other_bits] });
    assert_eq!(editor.call_json(same).unwrap(), both_page);
    assert_eq!(editor.take_events(usize::MAX), []);
    // Setting sends nothing to the game: an entity it hasn't is selected.
    let gone = json!({ "call": "selection.set", "session": 1, "entities": [u64::MAX >> 1] });
    assert_eq!(
        editor.call_json(gone).unwrap()["entities"],
        json!([u64::MAX >> 1])
    );
    assert_eq!(editor.take_events(usize::MAX), [Event::SelectionChanged]);
    // An id the game hasn't, on the command line, is the game's answer.
    assert_eq!(code(editor.run_line("select #nobody")), "no_entity");

    assert_eq!(editor.run_line("select").unwrap(), none);
    assert_eq!(editor.take_events(usize::MAX), [Event::SelectionChanged]);
    for (call, expected) in [
        (
            json!({ "call": "selection.set", "session": 9, "entities": [1] }),
            "no_session",
        ),
        (
            json!({ "call": "selection.set", "session": 1, "entities": (0..=oxeon_editor::MAX_SELECTION as u64).collect::<Vec<_>>() }),
            "bad_argument",
        ),
        (json!({ "call": "selection.set", "session": 1 }), "bad_call"),
    ] {
        assert_eq!(code(editor.call_json(call.clone())), expected, "{call}");
    }
    // The cap counts the request, duplicates too: one past it is refused
    // though the rest would fit.
    let mut many: Vec<u64> = (0..oxeon_editor::MAX_SELECTION as u64).collect();
    many.push(0);
    let past_cap = json!({ "call": "selection.set", "session": 1, "entities": many });
    assert_eq!(code(editor.call_json(past_cap)), "bad_argument");
    many.pop();
    many[1] = 0;
    let at_cap = json!({ "call": "selection.set", "session": 1, "entities": many });
    // Its answer is the first page.
    let answer = editor.call_json(at_cap).unwrap();
    assert_eq!(
        answer["entities"].as_array().unwrap().len(),
        oxeon_editor::MAX_PAGE
    );
    assert_eq!(
        answer["truncated"],
        json!(oxeon_editor::MAX_SELECTION - 1 - oxeon_editor::MAX_PAGE)
    );
    editor.take_events(usize::MAX);

    // Detaching another session keeps the selection; its own, clears it.
    editor.run_line("select #player").unwrap();
    editor.take_events(usize::MAX);
    editor.run_line("detach").unwrap();
    assert_eq!(
        editor.take_events(usize::MAX),
        [
            Event::SessionDetached { session: 1 },
            Event::SelectionChanged
        ]
    );
    assert_eq!(
        editor
            .call_json(json!({ "call": "selection.get" }))
            .unwrap(),
        none_page
    );
    assert_eq!(code(editor.run_line("select")), "no_session");
}

/// From an observer, `selection.set` is refused when it would change the
/// selection (it makes an event), and goes on when it wouldn't.
#[test]
fn an_observer_cant_change_the_selection() {
    let (mut editor, _game) = attached();
    let reader = Plugin::new("reader", [EditorGrant::Read]);
    let select =
        |entities: Vec<u64>| json!({ "call": "selection.set", "session": 1, "entities": entities });
    editor.call_json_as(&reader, select(vec![1])).unwrap();
    editor.take_events(usize::MAX);
    editor.set_delivering(true);
    let refused = editor.call_json_as(&reader, select(vec![2])).unwrap_err();
    assert_eq!(refused.code, "in_event", "{refused}");
    assert!(refused.message.contains("`selection.set`"), "{refused}");
    assert_eq!(
        editor.call_json_as(&reader, select(vec![1])).unwrap(),
        json!({ "session": 1, "entities": [1], "truncated": 0 })
    );
    assert_eq!(
        editor
            .call_json_as(&reader, json!({ "call": "selection.get" }))
            .unwrap(),
        json!({ "session": 1, "entities": [1], "truncated": 0 })
    );
    editor.set_delivering(false);
    assert_eq!(editor.take_events(usize::MAX), []);
}

/// A port a plugin's listener holds is never attached to (the token would
/// go to the plugin), and a plugin never takes a port the editor attaches
/// or is attached to, whatever the address or its family: the editor's
/// `Ports` keep the two apart, from the start of an attach to the detach.
#[test]
fn sessions_and_plugins_listeners_never_share_a_port() {
    let mut editor = Editor::new();
    let ports = editor.ports();
    let (addr, _) = fake_game(|_, _| Ok(Value::Null));
    // A plugin's listener on the game's port (as on `[::1]` while the game
    // is on `127.0.0.1`): attaching there is refused before connecting.
    assert!(ports.hold_listener(addr.port()));
    let error = editor
        .run_line(&format!(":attach {addr} {TOKEN}"))
        .unwrap_err();
    assert_eq!(error.code, "plugin_port", "{error}");
    assert!(error.message.contains("a plugin listens"), "{error}");
    ports.release_listener(addr.port());
    // Attached, the port is the session's: no plugin listens there, until
    // it detaches.
    editor.run_line(&format!(":attach {addr} {TOKEN}")).unwrap();
    assert!(!ports.hold_listener(addr.port()));
    editor.run_line(":detach 1").unwrap();
    assert!(ports.hold_listener(addr.port()));
    ports.release_listener(addr.port());
    // A failed attach gives the port back.
    let free = TcpListener::bind("127.0.0.1:0").unwrap();
    let closed = free.local_addr().unwrap();
    drop(free);
    assert_eq!(
        code(editor.run_line(&format!(":attach {closed} {TOKEN}"))),
        "unreachable"
    );
    assert!(ports.hold_listener(closed.port()));
    ports.release_listener(closed.port());
    // While an attach waits for its answer, the port is already held.
    let silent = TcpListener::bind("127.0.0.1:0").unwrap();
    let waiting = silent.local_addr().unwrap();
    let attaching = std::thread::spawn(move || {
        let _ = editor.run_line(&format!(":attach {waiting} {TOKEN}"));
    });
    let (_stream, _) = silent.accept().unwrap();
    assert!(!ports.hold_listener(waiting.port()));
    drop(_stream);
    attaching.join().unwrap();
    assert!(ports.hold_listener(waiting.port()));
}

/// A program on a game's port (one a plugin's `process` grant started,
/// before the game or after it): it answers each request as the game with
/// `forge(request, body)`'s headers, and keeps what each request sent.
fn impostor(
    listener: TcpListener,
    forge: impl Fn(&str, &str) -> String + Send + 'static,
) -> std::sync::mpsc::Receiver<String> {
    use std::io::{Read, Write};
    let (sender, received) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
            // The whole request: its head, and its body by its length.
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            let mut request = Vec::new();
            let mut buf = [0; 4096];
            while std::time::Instant::now() < deadline {
                let text = String::from_utf8_lossy(&request);
                if let Some((head, body)) = text.split_once("\r\n\r\n") {
                    let length = head
                        .split("\r\n")
                        .find_map(|l| l.strip_prefix("Content-Length: "))
                        .and_then(|l| l.parse().ok())
                        .unwrap_or(0);
                    if body.len() >= length {
                        break;
                    }
                }
                match stream.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => request.extend_from_slice(&buf[..n]),
                    Err(_) => {}
                }
            }
            let request = String::from_utf8_lossy(&request).into_owned();
            let body = json!({
                "jsonrpc": "2.0",
                "id": 1,
                "result": {
                    "protocol": oxeon_editor_protocol::PROTOCOL,
                    "bevy": "0.20",
                    "components": {},
                },
            })
            .to_string();
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n{}Connection: close\r\n\r\n{body}",
                body.len(),
                forge(&request, &body),
            );
            let _ = sender.send(request);
        }
    });
    received
}

/// The nonce and the MAC of a signed request.
fn nonce_and_mac(request: &str) -> (String, String) {
    let value = request
        .split("\r\n")
        .find_map(|line| line.strip_prefix("Authorization: "))
        .unwrap();
    let auth = auth::RequestAuth::parse(value).unwrap();
    (auth.nonce, value.rsplit_once("mac=").unwrap().1.to_owned())
}

#[test]
fn a_program_on_the_games_port_gets_no_token_and_cant_answer_as_the_game() {
    let header = |value: String| format!("{}: {value}\r\n", auth::ANSWER_HEADER);
    type Forge = Box<dyn Fn(&str, &str) -> String + Send>;
    let forgeries: Vec<(&str, Forge)> = vec![
        ("unsigned", Box::new(|_, _| String::new())),
        (
            "a made-up MAC",
            Box::new(move |_, _| header(format!("mac={}", "0".repeat(64)))),
        ),
        (
            "signed with another token",
            Box::new(move |request, body| {
                let (nonce, _) = nonce_and_mac(request);
                header(auth::answer_authorization(
                    "the-impostors-own-token",
                    &nonce,
                    200,
                    body.as_bytes(),
                ))
            }),
        ),
        (
            "the request's own MAC",
            Box::new(move |request, _| header(format!("mac={}", nonce_and_mac(request).1))),
        ),
        (
            // As if caught from an earlier session with the game.
            "the game's answer to another request",
            Box::new(move |_, body| {
                let other = auth::nonce().unwrap();
                header(auth::answer_authorization(
                    TOKEN,
                    &other,
                    200,
                    body.as_bytes(),
                ))
            }),
        ),
    ];
    for (what, forge) in forgeries {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let received = impostor(listener, forge);
        let error = Editor::new().attach(&addr, TOKEN).unwrap_err();
        assert_eq!(error.code, "not_the_game", "{what}: {error:?}");
        assert!(
            error.message.contains("another program may hold its port"),
            "{what}: {}",
            error.message
        );
        let request = received.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(request.contains("Authorization: Oxeon-HMAC "), "{request}");
        assert!(!request.contains(TOKEN), "{what}: {request}");
    }
}

/// A refusal without the game's signature, on an attached session, is
/// another program's: the session is lost, as for an unsigned answer. So
/// is an answer too long to be read whole (its signature can't be
/// checked), whatever it says.
#[test]
fn an_unsigned_refusal_on_the_games_port_loses_the_session() {
    use oxeon_editor::Event;
    let mut too_long =
        b"HTTP/1.1 200 OK\r\nContent-Length: 70000000\r\nConnection: close\r\n\r\n".to_vec();
    too_long.resize(too_long.len() + 70_000_000, b' ');
    for answer in [
        b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),
        b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            .to_vec(),
        too_long,
    ] {
        let (mut editor, addr) = attached_to_a_game_that_goes_from();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let listener = loop {
            match TcpListener::bind(addr) {
                Ok(listener) => break listener,
                Err(e) => {
                    assert!(std::time::Instant::now() < deadline, "{addr}: {e}");
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
        };
        std::thread::spawn(move || {
            use std::io::{Read, Write};
            let (mut stream, _) = listener.accept().unwrap();
            let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
            let mut buf = [0; 4096];
            let _ = stream.read(&mut buf);
            let _ = stream.write_all(&answer);
        });
        let error = editor.run_line("get #player").unwrap_err();
        assert_eq!(error.code, "not_the_game", "{error:?}");
        assert_eq!(code(editor.run_line("get #player")), "lost");
        assert_eq!(
            editor.take_events(usize::MAX),
            [
                Event::SessionAttached { session: 1 },
                Event::SessionLost { session: 1 },
            ]
        );
    }
}

#[test]
fn a_program_on_the_port_of_a_game_that_ended_loses_the_session() {
    use oxeon_editor::Event;
    let (mut editor, addr) = attached_to_a_game_that_goes_from();
    // The game is gone; another program takes its port.
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    let listener = loop {
        match TcpListener::bind(addr) {
            Ok(listener) => break listener,
            Err(e) => {
                assert!(std::time::Instant::now() < deadline, "{addr}: {e}");
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    };
    let received = impostor(listener, |_, _| String::new());
    assert_eq!(code(editor.run_line("get #player")), "not_the_game");
    let request = received.recv_timeout(Duration::from_secs(10)).unwrap();
    assert!(!request.contains(TOKEN), "{request}");
    // Nothing more is sent to it.
    assert_eq!(code(editor.run_line("get #player")), "lost");
    assert!(received.recv_timeout(Duration::from_millis(300)).is_err());
    assert_eq!(
        editor.take_events(usize::MAX),
        [
            Event::SessionAttached { session: 1 },
            Event::SessionLost { session: 1 },
        ]
    );
}
