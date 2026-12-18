//! The editor against its reference game (docs/EDITOR.md): dodge runs
//! headless with the companion, and the editor attaches and reads one of
//! its entities by stable id.

mod common;

use common::{attach, free_port, start_dodge};
use oxeon_editor::Editor;
use serde_json::{Value, json};

#[test]
fn reads_dodges_score_text_by_stable_id() {
    let port = free_port();
    let _game = start_dodge(port);
    let mut editor = Editor::new();
    let session = attach(&mut editor, port);
    assert_eq!(session["bevy"], json!("0.20"));
    assert_eq!(session["state"], json!("attached"));

    let score = editor.run_line("get #score").unwrap();
    assert_eq!(score["id"], json!("score"));
    assert!(score["entity"].is_u64(), "{score}");
    let components = &score["components"];
    let text = components["bevy_sprite::text2d::Text2d"].as_str().unwrap();
    assert!(text.starts_with("score "), "{text}");
    assert_eq!(
        components["bevy_transform::components::transform::Transform"]["translation"],
        json!([0.0, 280.0, 1.0])
    );
    // dodge's own marker isn't registered for reflection: listed, not read.
    assert!(
        score["skipped"]["dodge_dev::dodge::ScoreText"].is_string(),
        "{score}"
    );

    // One component, by its short name; the camera by its id.
    let text = editor.run_line("get #score Text2d").unwrap();
    assert_eq!(text["components"].as_object().unwrap().len(), 1, "{text}");
    let camera = editor.run_line("get #camera").unwrap();
    assert!(
        camera["components"]["bevy_camera::components::Camera2d"].is_object(),
        "{camera}"
    );
    assert_ne!(camera["entity"], score["entity"]);

    // Dodge's time per frame, and the editor's share of it.
    let timing = editor.run_line("timing").unwrap();
    assert!(timing["frames"].as_u64().unwrap() > 0, "{timing}");
    assert!(
        timing["remote_us"].as_u64().unwrap() <= timing["frame_us"].as_u64().unwrap(),
        "{timing}"
    );
}

/// Edits through the edit log: the score text's place, which nothing in
/// dodge moves, is applied and reverted; its text, which dodge writes every
/// frame, is overwritten by the game.
#[test]
fn edits_dodges_score_text() {
    const TRANSFORM: &str = "bevy_transform::components::transform::Transform";
    const TEXT: &str = "bevy_sprite::text2d::Text2d";
    let port = free_port();
    let _game = start_dodge(port);
    let mut editor = Editor::new();
    attach(&mut editor, port);

    let entry = editor
        .run_line("set #score Transform.translation.1 100")
        .unwrap();
    assert_eq!(entry["id"], json!("score"));
    assert_eq!(entry["component"], json!(TRANSFORM));
    assert_eq!((&entry["old"], &entry["new"]), (&json!(280.0), &json!(100)));
    assert_eq!(entry["state"], json!("applied"), "{entry}");
    let score = editor.run_line("get #score Transform").unwrap();
    assert_eq!(
        score["components"][TRANSFORM]["translation"],
        json!([0.0, 100.0, 1.0])
    );

    let reverted = editor.run_line("revert 1").unwrap();
    assert_eq!(reverted["state"], json!("reverted"));
    let score = editor.run_line("get #score Transform").unwrap();
    assert_eq!(
        score["components"][TRANSFORM]["translation"],
        json!([0.0, 280.0, 1.0])
    );

    // dodge's `show_score` writes the text every frame it differs.
    let entry = editor
        .run_line("set #score Text2d \"hello there\"")
        .unwrap();
    assert_eq!(entry["component"], json!(TEXT));
    assert_eq!(entry["new"], json!("hello there"));
    assert!(
        entry["old"].as_str().unwrap().starts_with("score "),
        "{entry}"
    );
    assert_eq!(entry["state"], json!("overwritten"), "{entry}");
    assert_eq!(code_of(editor.run_line("revert 2")), "overwritten");
    let text = editor.run_line("get #score Text2d").unwrap();
    assert!(
        text["components"][TEXT]
            .as_str()
            .unwrap()
            .starts_with("score "),
        "{text}"
    );
    let log = editor.run_line("log").unwrap();
    let states: Vec<&Value> = log
        .as_array()
        .unwrap()
        .iter()
        .map(|e| &e["state"])
        .collect();
    assert_eq!(states, [&json!("reverted"), &json!("overwritten")]);
}

/// `world.set` of an immutable component (`ChildOf` in Bevy 0.20) is
/// refused as `bad_argument` naming it immutable, nothing logged: Bevy's
/// reflection would have panicked the game, which goes on answering.
#[test]
fn an_immutable_component_isnt_set() {
    let port = free_port();
    let _game = start_dodge(port);
    let mut editor = Editor::new();
    attach(&mut editor, port);
    let rows = editor.run_line("entities").unwrap();
    let mark = rows["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["name"] == "Centre mark")
        .unwrap_or_else(|| panic!("{rows}"))
        .clone();
    let score = editor.run_line("get #score").unwrap()["entity"].clone();
    let error = editor
        .run_line(&format!(
            "set {} ChildOf {score}",
            mark["display"].as_str().unwrap()
        ))
        .expect_err("refused");
    assert_eq!(error.code, "bad_argument", "{error:?}");
    assert!(
        error.message.contains("bevy_ecs::hierarchy::ChildOf")
            && error.message.contains("immutable"),
        "{error:?}"
    );
    assert_eq!(editor.run_line("log").unwrap(), json!([]));
    let again = editor.run_line("entities").unwrap();
    let parent = again["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["name"] == "Centre mark")
        .map(|row| row["parent"].clone());
    assert_eq!(parent, Some(mark["parent"].clone()), "{again}");
}

fn code_of(result: Result<Value, oxeon_editor::ApiError>) -> String {
    result.expect_err("an error").code
}

/// `world.entities` lists dodge's own entities, by index, with their
/// stable ids, and leaves out Bevy's: its resources (Bevy 0.20 keeps them
/// as entities) and its observers and registered systems (about 140 in
/// dodge), which the companion marks.
#[test]
fn lists_dodges_entities_without_bevys_own() {
    let port = free_port();
    let _game = start_dodge(port);
    let mut editor = Editor::new();
    attach(&mut editor, port);
    let rows = editor.run_line("entities").unwrap();
    assert_eq!(rows["truncated"], json!(0), "{rows}");
    let rows = rows["rows"].as_array().unwrap();
    for id in ["camera", "score"] {
        assert_eq!(
            rows.iter().filter(|row| row["id"] == id).count(),
            1,
            "{id}: {rows:?}"
        );
    }
    let bevys = [
        "bevy_ecs::resource::IsResource",
        "bevy_ecs::observer::distributed_storage::Observer",
        "bevy_ecs::system::system_registry::SystemIdMarker",
        "oxeon_editor_companion::Internal",
    ];
    for row in rows {
        let entity = editor
            .run_line(&format!("get {}", row["display"].as_str().unwrap()))
            .unwrap();
        // Read or not (Bevy's markers aren't `Reflect`), every component
        // the entity has is under one of the two.
        for path in bevys {
            assert!(
                entity["components"].get(path).is_none() && entity["skipped"].get(path).is_none(),
                "{path}: {entity}"
            );
        }
    }
}
