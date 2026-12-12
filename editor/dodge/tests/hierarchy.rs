//! The hierarchy panel (`editor/examples/hierarchy`), an example plugin,
//! against dodge: installed from its folder as a user installs it, run by
//! the editor's app headless, its rows read from the app's world as the
//! user attaches, renames an entity and detaches.

mod common;

use bevy::prelude::*;
use serde_json::Value;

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
    let count = entities.as_array().unwrap().len();
    assert_eq!(lines[0].0, format!("{count} entities"), "{lines:?}");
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
