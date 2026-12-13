//! The hierarchy panel (`editor/examples/hierarchy`), an example plugin,
//! against dodge: installed from its folder as a user installs it, run by
//! the editor's app headless, its rows read from the app's world as the
//! user attaches, renames an entity, selects one and detaches.

mod common;

use bevy::prelude::*;
use bevy_ui_widgets::Button;
use serde_json::{Value, json};

use common::{Run, attach, example, first, free_port, start_dodge};

const PANEL: &str = "hierarchy.tree";

/// The panel shows dodge's entities as a tree, each under its parent, named
/// as the command line names it, and follows the session and the edits.
#[test]
fn the_hierarchy_panel_shows_dodges_entities() {
    let port = free_port();
    let _game = start_dodge(port);
    let mut run = Run::start("hierarchy-tree", &[(example("hierarchy"), "read")]);
    let theme = run.theme();
    assert_eq!(
        run.lines_once(PANEL, |l| first(l, "No game attached")),
        [("No game attached".to_owned(), theme.text_muted)],
        "{:?} {:?}",
        run.refused,
        run.reports
    );
    let panels = run.line(":panels");
    assert_eq!(panels[0]["name"], PANEL);
    assert_eq!(panels[0]["title"], "Hierarchy");
    assert_eq!(panels[0]["dock"], "left");
    let rows = run.rows(PANEL);
    assert_eq!(
        run.app.world().get::<BackgroundColor>(rows).map(|b| b.0),
        Some(theme.surface)
    );

    attach(&mut run.editor().editor, port);
    let lines = run.lines_once(PANEL, |l| {
        l.iter().any(|(t, _)| t == "Camera #camera") && l.iter().any(|(t, _)| t == "Score #score")
    });
    // The core's list: the same entities, the camera's mark under it.
    let entities = run.line(":entities");
    assert_eq!(entities["truncated"], 0, "{entities}");
    let entities = entities["rows"].clone();
    let named = |name: &str| -> Value {
        entities
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["name"] == name)
            .unwrap_or_else(|| panic!("no {name}: {entities}"))
            .clone()
    };
    let (camera, mark) = (named("Camera"), named("Centre mark"));
    assert_eq!(mark["parent"], camera["entity"]);
    let mark_line = format!("  Centre mark {}", mark["display"].as_str().unwrap());
    let at = lines
        .iter()
        .position(|(t, _)| t == "Camera #camera")
        .unwrap();
    assert_eq!(
        lines[at],
        ("Camera #camera".to_owned(), theme.text),
        "{lines:?}"
    );
    assert_eq!(lines[at + 1], (mark_line, theme.text), "{lines:?}");
    // Every row of the core's list, Bevy's observers and systems left out
    // (dodge has about 140), so all fit in the panel's fuel.
    // dodge spawns blocks as it runs, so the core's list (read after the
    // panel's) may count one more: the panel's line counts its own rows.
    let count = lines.len() - 1;
    assert_eq!(lines[0].0, format!("{count} entities"), "{lines:?}");
    let core = entities.as_array().unwrap().len();
    assert!(
        count.abs_diff(core) <= 2,
        "panel {count}, core {core}: {lines:?}"
    );
    assert_eq!(lines[0].1, theme.text_muted);
    // dodge's player, unnamed: as Bevy displays it, muted, a root.
    let player = entities
        .as_array()
        .unwrap()
        .iter()
        .find(|row| {
            row.get("name").is_none() && row.get("id").is_none() && row.get("parent").is_none()
        })
        .unwrap()["display"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        lines.contains(&(player.clone(), theme.text_muted)),
        "{player}: {lines:?}"
    );

    // An edit renames the score: its line follows.
    run.line("set #score Name Points");
    let lines = run.lines_once(PANEL, |l| l.iter().any(|(t, _)| t == "Points #score"));
    assert!(!lines.iter().any(|(t, _)| t == "Score #score"), "{lines:?}");

    run.line("detach");
    run.lines_once(PANEL, |l| first(l, "No game attached"));
    run.assert_ran();
}

/// Pressing an entity's row (Bevy's `Activate`, as a click gives) selects
/// it: the row shows the selection, wherever it was set, and the
/// inspector beside the hierarchy follows.
#[test]
fn pressing_a_row_selects_its_entity() {
    let port = free_port();
    let _game = start_dodge(port);
    let mut run = Run::start(
        "hierarchy-select",
        &[
            (example("hierarchy"), "read"),
            (example("inspector"), "read"),
        ],
    );
    let theme = run.theme();
    attach(&mut run.editor().editor, port);
    run.lines_once(PANEL, |l| l.iter().any(|(t, _)| t == "Score #score"));
    let selected = |run: &mut Run, text: &str| -> bool {
        let row = run.line_entity(PANEL, text);
        run.app.world().get::<BackgroundColor>(row).map(|b| b.0) == Some(theme.selection)
    };
    // Entities' rows are buttons; the summary isn't.
    let summary = run.line_entities(PANEL)[0].2;
    assert!(run.app.world().get::<Button>(summary).is_none());
    let score = run.line_entity(PANEL, "Score #score");
    assert!(run.app.world().get::<Button>(score).is_some());
    assert!(!selected(&mut run, "Score #score"));

    run.press(score);
    let bits = run.line(":get #score")["entity"].clone();
    assert_eq!(
        run.editor()
            .editor
            .call_json(json!({ "call": "selection.get" }))
            .unwrap(),
        json!({ "session": 1, "entities": [bits], "truncated": 0 }),
        "{:?}",
        run.logs
    );
    run.lines_once("inspector.entity", |l| first(l, "Score #score"));
    for _ in 0..50 {
        if selected(&mut run, "Score #score") {
            break;
        }
        run.frames(1);
    }
    assert!(selected(&mut run, "Score #score"));
    assert!(!selected(&mut run, "Camera #camera"));

    // Selected elsewhere (the command line): the rows follow.
    run.line(":select #camera");
    for _ in 0..50 {
        if selected(&mut run, "Camera #camera") {
            break;
        }
        run.frames(1);
    }
    assert!(selected(&mut run, "Camera #camera"));
    assert!(!selected(&mut run, "Score #score"));
    run.lines_once("inspector.entity", |l| first(l, "Camera #camera"));

    // A row of a session detached since (pressed before the panel shows
    // it): the refusal is logged, and nothing is selected.
    let score = run.line_entity(PANEL, "Score #score");
    run.line("detach");
    run.press(score);
    assert_eq!(
        run.editor()
            .editor
            .call_json(json!({ "call": "selection.get" }))
            .unwrap(),
        json!({ "entities": [], "truncated": 0 })
    );
    run.frames(1);
    assert!(
        run.logs
            .iter()
            .any(|l| l.contains("hierarchy: can't select: no_session")),
        "{:?}",
        run.logs
    );
    run.lines_once(PANEL, |l| first(l, "No game attached"));
    run.assert_ran();
}
