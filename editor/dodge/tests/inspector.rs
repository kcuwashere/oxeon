//! The inspector panel (`editor/examples/inspector`), an example plugin,
//! against dodge: installed from its folder as a user installs it, run by
//! the editor's app headless, its rows read from the app's world as the
//! user selects entities, edits one and detaches.

mod common;

use bevy::prelude::*;

use common::{Run, attach, example, first, free_port, start_dodge};

const PANEL: &str = "inspector.entity";

/// The panel follows the selection: the first selected entity's
/// components, by short name and sorted, each field on a line of its own,
/// as the core reads them.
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
    // name (the core's JSON keeps no order).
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
    let translation =
        &score["components"]["bevy_transform::components::transform::Transform"]["translation"];
    let [x, y, z] = [0, 1, 2].map(|i| translation[i].to_string());
    assert_eq!(
        transform,
        [
            "  rotation: [0.0, 0.0, 0.0, 1.0]".to_owned(),
            "  scale: [1.0, 1.0, 1.0]".to_owned(),
            format!("  translation: [{x}, {y}, {z}]"),
        ],
        "{lines:?}"
    );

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
