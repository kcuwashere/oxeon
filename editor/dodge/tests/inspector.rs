//! The inspector panel (`editor/examples/inspector`), an example plugin,
//! against dodge: installed from its folder as a user installs it, run by
//! the editor's app headless, its rows read from the app's world as the
//! user selects entities, edits one (on the command line and with the
//! panel's buttons) and detaches.

mod common;

use bevy::prelude::*;

use common::{Run, attach, example, first, free_port, start_dodge};
use serde_json::Value;

const PANEL: &str = "inspector.entity";
const TRANSFORM: &str = "bevy_transform::components::transform::Transform";

/// The button `label` (`-`, `+`) on the panel's line `text`.
fn button(run: &mut Run, text: &str, label: &str) -> Entity {
    let row = run.line_entity(PANEL, text);
    let world = run.app.world();
    world
        .get::<Children>(row)
        .unwrap_or_else(|| panic!("{text:?} has no buttons"))
        .iter()
        .find(|b| world.get::<Text>(*b).is_some_and(|t| t.0 == label))
        .unwrap_or_else(|| panic!("{text:?} has no {label:?}"))
}

/// The score's `translation.1` as the inspector shows it.
fn score_y(run: &mut Run) -> Value {
    run.line(":get #score")["components"][TRANSFORM]["translation"][1].clone()
}

/// `y` moved by `by`, as the game writes it back (an `f32`'s JSON).
fn moved(y: &Value, by: f64) -> Value {
    Value::from((y.as_f64().unwrap() + by) as f32 as f64)
}

/// The panel follows the selection: the first selected entity's
/// components, by short name and sorted, each field on a line of its own,
/// as the core reads them, each number on a line of its own with buttons.
/// Approved `read` alone, a press is refused (`not_granted`), shown.
#[test]
fn the_inspector_shows_the_selected_entity() {
    let port = free_port();
    let _game = start_dodge(port);
    let mut run = Run::start("inspector", &[(example("inspector"), "read")]);
    let theme = run.theme();
    assert_eq!(
        run.lines_once(PANEL, |l| first(l, "Nothing selected")),
        [("Nothing selected".to_owned(), theme.text_muted)],
        "{:?} {:?}",
        run.refused,
        run.reports
    );
    let panels = run.line(":panels");
    assert_eq!(panels[0]["name"], PANEL);
    assert_eq!(panels[0]["title"], "Inspector");
    assert_eq!(panels[0]["dock"], "right");
    let rows = run.rows(PANEL);
    assert_eq!(
        run.app.world().get::<BackgroundColor>(rows).map(|b| b.0),
        Some(theme.surface)
    );

    attach(&mut run.editor().editor, port);
    run.line(":select #score");
    let lines = run.lines_once(PANEL, |l| first(l, "Score #score"));
    assert_eq!(lines[0].1, theme.text);
    // Each component the core reads, by the last part of its path, sorted.
    let score = run.line(":get #score");
    let mut names: Vec<String> = score["components"]
        .as_object()
        .unwrap()
        .keys()
        .map(|path| path.rsplit("::").next().unwrap().to_owned())
        .collect();
    names.sort();
    let shown: Vec<String> = lines
        .iter()
        .filter(|(_, color)| *color == theme.accent)
        .map(|(text, _)| text.clone())
        .collect();
    assert_eq!(shown, names, "{lines:?}");
    // What the game couldn't give, last, muted, with why, cut short.
    let skipped = score["skipped"].as_object().unwrap();
    assert!(!skipped.is_empty(), "{score}");
    let tail = &lines[lines.len() - skipped.len()..];
    let mut named: Vec<&str> = Vec::new();
    for (text, color) in tail {
        assert_eq!(*color, theme.text_muted, "{text}");
        let (name, why) = text.split_once(": ").unwrap();
        assert!(why.chars().count() <= 80, "{text}");
        named.push(name);
    }
    let mut expected: Vec<&str> = skipped
        .keys()
        .map(|path| path.rsplit("::").next().unwrap())
        .collect();
    named.sort();
    expected.sort();
    assert_eq!(named, expected, "{lines:?}");
    // A value alone below its name; a struct's fields one per line, by
    // name (the core's JSON keeps no order), a short list of numbers one
    // line per number.
    let after = |name: &str| -> Vec<String> {
        let at = lines
            .iter()
            .position(|(t, c)| t == name && *c == theme.accent)
            .unwrap_or_else(|| panic!("no {name}: {lines:?}"));
        lines[at + 1..]
            .iter()
            .take_while(|(_, c)| *c == theme.text)
            .map(|(t, _)| t.clone())
            .collect()
    };
    assert_eq!(after("Name"), ["  \"Score\""]);
    assert_eq!(after("StableId"), ["  \"score\""]);
    let transform = after("Transform");
    let mut expected = Vec::new();
    for field in ["rotation", "scale", "translation"] {
        let numbers = score["components"][TRANSFORM][field].as_array().unwrap();
        for (i, n) in numbers.iter().enumerate() {
            expected.push(format!("  {field}.{i}: {n}"));
        }
    }
    assert_eq!(transform, expected, "{lines:?}");
    assert!(expected.contains(&"  rotation.3: 1.0".to_owned()));

    // Approved `read` alone: a press is refused, shown above the entity,
    // and nothing is written.
    let y = score_y(&mut run);
    let plus = button(&mut run, &format!("  translation.1: {y}"), "+");
    run.press(plus);
    let lines = run.lines_once(PANEL, |l| {
        l.first()
            .is_some_and(|(t, _)| t.starts_with("not_granted: "))
    });
    assert!(lines[0].0.starts_with("not_granted: "), "{lines:?}");
    assert!(lines[0].0.contains("`edit`"), "{lines:?}");
    assert_eq!(lines[0].1, theme.warning);
    assert_eq!(lines[1].0, "Score #score");
    assert_eq!(run.line(":log"), serde_json::json!([]));
    assert_eq!(score_y(&mut run), y);

    // An edit renames the score: the panel follows.
    run.line("set #score Name Points");
    let lines = run.lines_once(PANEL, |l| first(l, "Points #score"));
    assert!(
        lines.contains(&("  \"Points\"".to_owned(), theme.text)),
        "{lines:?}"
    );

    // Two selected: the first is shown, the rest counted.
    run.line(":select #camera #score");
    let lines = run.lines_once(PANEL, |l| first(l, "Camera #camera"));
    assert_eq!(
        lines[1],
        ("and 1 more selected".to_owned(), theme.text_muted)
    );

    // One the game hasn't: the core's error, as a warning.
    run.line(":select 4000v0");
    let lines = run.lines_once(PANEL, |l| l.len() == 1 && l[0].0.starts_with("no_entity: "));
    assert_eq!(lines[0].1, theme.warning);

    run.line(":select #score");
    run.lines_once(PANEL, |l| first(l, "Points #score"));
    run.line("detach");
    run.lines_once(PANEL, |l| first(l, "Nothing selected"));
    run.assert_ran();
}

/// With `edit`, a number's `+` and `-` write it a step away through the
/// edit log (`world.set`), which `:revert` undoes; the panel follows.
#[test]
fn the_inspectors_buttons_edit_numbers() {
    let port = free_port();
    let _game = start_dodge(port);
    let mut run = Run::start("inspector-edit", &[(example("inspector"), "edit")]);
    attach(&mut run.editor().editor, port);
    run.line(":select #score");
    run.lines_once(PANEL, |l| first(l, "Score #score"));
    let y = score_y(&mut run);
    let line = |y: &Value| format!("  translation.1: {y}");
    let plus = button(&mut run, &line(&y), "+");
    run.press(plus);
    let up = moved(&y, 1.0);
    run.lines_once(PANEL, |l| l.iter().any(|(t, _)| *t == line(&up)));
    assert_eq!(score_y(&mut run), up);
    let log = run.line(":log");
    assert_eq!(log.as_array().unwrap().len(), 1, "{log}");
    let entry = &log[0];
    assert_eq!(entry["component"], TRANSFORM, "{entry}");
    assert_eq!(entry["field"], "translation.1", "{entry}");
    assert_eq!(entry["id"], "score", "{entry}");
    assert_eq!(entry["state"], "applied", "{entry}");

    // Undone through the log: the panel follows.
    run.line(":revert 1");
    run.lines_once(PANEL, |l| l.iter().any(|(t, _)| *t == line(&y)));
    assert_eq!(score_y(&mut run), y);

    let minus = button(&mut run, &line(&y), "-");
    run.press(minus);
    let down = moved(&y, -1.0);
    run.lines_once(PANEL, |l| l.iter().any(|(t, _)| *t == line(&down)));
    assert_eq!(score_y(&mut run), down);
    assert_eq!(run.line(":log").as_array().unwrap().len(), 2);
    run.assert_ran();
}
