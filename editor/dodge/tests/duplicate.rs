//! The duplicate tool (`editor/examples/duplicate`), an example plugin,
//! against dodge: installed from its folder as a user installs it, its
//! command `:duplicate` copies the selected entities (the camera's child,
//! `Centre mark`, and the score) with `world.get` and `world.spawn`, the
//! copies become the selection, each copy is an entry of the edit log,
//! and `:revert` despawns it. A run copies what fits in the plugin's
//! calls of one frame; the entities left stay selected for the next run.

mod common;

use std::time::{Duration, Instant};

use serde_json::{Value, json};

use common::{Run, attach, example, free_port, start_dodge};

const TRANSFORM: &str = "bevy_transform::components::transform::Transform";
const NAME: &str = "bevy_ecs::name::Name";
const CHILD_OF: &str = "bevy_ecs::hierarchy::ChildOf";
const STABLE_ID: &str = "oxeon_editor_companion::StableId";

/// The row of `:entities` named `name`, once the game has it.
fn named(run: &mut Run, name: &str) -> Value {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let entities = run.line(":entities");
        let row = entities["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["name"] == name)
            .cloned();
        if let Some(row) = row {
            return row;
        }
        assert!(Instant::now() < deadline, "no {name}: {entities}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn get(run: &mut Run, bits: &Value) -> Result<Value, String> {
    run.editor()
        .editor
        .call_json(json!({ "call": "world.get", "session": 1, "entity": { "entity": bits } }))
        .map_err(|e| e.code)
}

/// The selection's entities.
fn selection(run: &mut Run) -> Value {
    run.editor()
        .editor
        .call_json(json!({ "call": "selection.get" }))
        .unwrap()["entities"]
        .clone()
}

/// The copies have the originals' values (the mark's parent too, so it is
/// the camera's child as well), but not the score's stable id; they are
/// selected, logged as spawns, and reverting each despawns it. Two
/// selected are copied by as many runs as the plugin's time per frame
/// takes, each run's answer saying what is left.
#[test]
fn duplicate_copies_the_selection_and_the_log_undoes_it() {
    let port = free_port();
    let _game = start_dodge(port);
    let mut run = Run::start("duplicate", &[(example("duplicate"), "edit")]);
    assert!(run.refused.is_empty(), "{:?}", run.refused);
    attach(&mut run.editor().editor, port);

    // Nothing selected: an error saying what to do.
    let none = run.editor().editor.run_line(":duplicate").unwrap_err();
    assert_eq!(none.code, "nothing_selected", "{none:?}");

    // The mark's copy: the same values, a sibling under the camera.
    let mark = named(&mut run, "Centre mark");
    let mark_display = mark["display"].as_str().unwrap().to_owned();
    run.line(&format!(":select {mark_display}"));
    let answer = run.line(":duplicate");
    assert_eq!(answer["failed"], json!([]), "{answer}");
    assert_eq!(answer["not_copied"], 0, "{answer}");
    assert!(answer.get("stopped").is_none(), "{answer}");
    assert_eq!(answer["copies"].as_array().unwrap().len(), 1, "{answer}");
    assert_eq!(answer["copies"][0]["of"], mark["entity"], "{answer}");
    assert_eq!(answer["copies"][0]["skipped"], json!({}), "{answer}");
    let mark_copy = answer["copies"][0]["entity"].clone();
    let original = get(&mut run, &mark["entity"]).unwrap();
    let copy = get(&mut run, &mark_copy).unwrap();
    for path in [TRANSFORM, NAME, CHILD_OF] {
        assert!(!original["components"][path].is_null(), "{original}");
        assert_eq!(
            copy["components"][path], original["components"][path],
            "{path}: {copy}"
        );
    }
    assert_eq!(selection(&mut run), json!([mark_copy]));
    let log = run.line(":log");
    assert_eq!(log.as_array().unwrap().len(), 1, "{log}");
    assert_eq!(log[0]["kind"], "spawn", "{log}");
    assert_eq!(log[0]["entity"], mark_copy, "{log}");
    assert_eq!(log[0]["state"], "applied", "{log}");

    // The score's copy: its values without its stable id, which the
    // answer says it left out, and why.
    run.frames(1);
    let score = run.line(":get #score");
    run.line(":select #score");
    let answer = run.line(":duplicate");
    assert_eq!(answer["failed"], json!([]), "{answer}");
    assert!(
        answer["copies"][0]["skipped"][STABLE_ID].is_string(),
        "{answer}"
    );
    let score_copy = answer["copies"][0]["entity"].clone();
    let copy = get(&mut run, &score_copy).unwrap();
    assert_eq!(
        copy["components"][TRANSFORM], score["components"][TRANSFORM],
        "{copy}"
    );
    assert_eq!(
        copy["components"][NAME], score["components"][NAME],
        "{copy}"
    );
    assert!(copy.get("id").is_none(), "{copy}");
    assert!(copy["components"].get(STABLE_ID).is_none(), "{copy}");

    // Both at once: each run copies what fits and leaves the rest
    // selected, until none is left; then the copies of the last run are
    // the selection.
    run.line(&format!(":select {mark_display} #score"));
    let mut copied = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        run.frames(1);
        let answer = run.line(":duplicate");
        assert_eq!(answer["failed"], json!([]), "{answer}");
        let copies = answer["copies"].as_array().unwrap().clone();
        let left = answer["not_copied"].as_u64().unwrap();
        assert_eq!(copied.len() + copies.len() + left as usize, 2, "{answer}");
        copied.extend(copies.iter().map(|c| c["of"].clone()));
        if left == 0 {
            assert!(answer.get("stopped").is_none(), "{answer}");
            let made: Vec<Value> = copies.iter().map(|c| c["entity"].clone()).collect();
            assert_eq!(selection(&mut run), Value::from(made));
            break;
        }
        let stopped = answer["stopped"].as_str().unwrap();
        assert!(stopped.starts_with("too_"), "{answer}");
        assert_eq!(selection(&mut run).as_array().unwrap().len(), left as usize);
        assert!(Instant::now() < deadline, "{answer}");
    }
    assert_eq!(copied, [mark["entity"].clone(), score["entity"].clone()]);

    // One spawn entry per copy; reverting each, newest first, despawns
    // it and leaves the originals.
    let log = run.line(":log");
    let entries = log.as_array().unwrap().clone();
    assert_eq!(entries.len(), 4, "{log}");
    for entry in entries.iter().rev() {
        assert_eq!(entry["kind"], "spawn", "{log}");
        run.line(&format!(":revert {}", entry["n"]));
        assert_eq!(get(&mut run, &entry["entity"]), Err("no_entity".to_owned()));
    }
    assert!(get(&mut run, &mark["entity"]).is_ok());
    assert!(get(&mut run, &score["entity"]).is_ok());
    run.assert_ran();
}
