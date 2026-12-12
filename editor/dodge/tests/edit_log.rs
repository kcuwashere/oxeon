//! The edit log panel (`editor/examples/edit_log`), the editor's first
//! example plugin, against dodge: installed from its folder as a user
//! installs it, run by the editor's app headless, its panel's rows read
//! from the app's world as the user edits dodge's score text.

mod common;

use bevy::prelude::*;
use serde_json::json;

use common::{Run, attach, example, first, free_port, start_dodge};

impl Run {
    /// The editor's app with the edit log installed (with `read`, all it
    /// asks for), in a configuration folder of its own.
    fn edit_log(name: &str) -> Run {
        Run::start(
            &format!("edit-log-{name}"),
            &[(example("edit_log"), "read")],
        )
    }
}

/// The panel lists the edits made to dodge, newest first, as they're
/// applied, overwritten by the game and reverted, each line in the colour
/// its state takes from the theme, and restyles when the theme changes.
#[test]
fn the_edit_log_panel_follows_edits_to_dodge() {
    let port = free_port();
    let _game = start_dodge(port);
    let mut run = Run::edit_log("panel");
    let theme = run.theme();
    assert_eq!(
        run.log_lines_once(|l| first(l, "No edits yet")),
        [("No edits yet".to_owned(), theme.text_muted)],
        "{:?} {:?}",
        run.refused,
        run.reports
    );
    assert!(run.refused.is_empty(), "{:?}", run.refused);
    let panels = run.line(":panels");
    assert_eq!(panels[0]["title"], "Edit log");
    assert_eq!(panels[0]["dock"], "bottom");
    let rows = run.log_rows();
    assert_eq!(
        run.app.world().get::<BackgroundColor>(rows).map(|b| b.0),
        Some(theme.surface)
    );

    attach(&mut run.editor().editor, port);
    run.line("set #score Transform.translation.1 100");
    assert_eq!(
        run.log_lines_once(|l| first(l, "1 edit")),
        [
            ("1 edit".to_owned(), theme.text_muted),
            (
                "1 applied #score Transform.translation.1: 280.0 -> 100".to_owned(),
                theme.text
            ),
        ]
    );

    // dodge writes its score text every frame: overwritten, a warning.
    run.line("set #score Text2d \"hello there\"");
    let lines = run.log_lines_once(|l| first(l, "2 edits, newest first"));
    assert_eq!(lines.len(), 3, "{lines:?}");
    assert!(
        lines[1]
            .0
            .starts_with("2 overwritten #score Text2d: \"score "),
        "{lines:?}"
    );
    assert!(lines[1].0.ends_with(" -> \"hello there\""), "{lines:?}");
    assert_eq!(lines[1].1, theme.warning);

    run.line("revert 1");
    let lines = run.log_lines_once(|l| l.len() == 3 && l[2].0.starts_with("1 reverted"));
    assert_eq!(
        lines[2],
        (
            "1 reverted #score Transform.translation.1: 280.0 -> 100".to_owned(),
            theme.text_muted
        )
    );

    // Another theme: the rows are made again in its colours and sizes.
    run.editor()
        .editor
        .call_json(
            json!({ "call": "theme.define", "name": "mine.light", "tokens": {
                "surface": "#fafafa", "surface_raised": "#eeeeee", "text": "#1a1a1a",
                "text_muted": "#595959", "accent": "#0b5cad", "selection": "#cce0ff",
                "warning": "#7a4d00", "error": "#b00020", "border": "#c0c0c0",
                "space": [3.0, 6.0, 12.0, 24.0], "font_size_small": 13.0, "font_size": 15.0,
                "font_size_large": 20.0, "line_height": 1.5
            }}),
        )
        .unwrap();
    run.line(":theme mine.light");
    run.frames(2);
    let light = run.theme();
    assert_eq!(light.name, "mine.light");
    let lines = run.log_lines();
    assert_eq!(
        lines.iter().map(|(_, c)| *c).collect::<Vec<_>>(),
        [light.text_muted, light.warning, light.text_muted]
    );
    let rows = run.log_rows();
    let world = run.app.world();
    assert_eq!(
        world.get::<BackgroundColor>(rows).map(|b| b.0),
        Some(light.surface)
    );
    let node = world.get::<Node>(rows).unwrap();
    assert_eq!(node.padding.left, Val::Px(6.0));
    assert_eq!(node.row_gap, Val::Px(13.0 * 0.5));
    let first = world.get::<Children>(rows).unwrap()[0];
    assert_eq!(
        world.get::<TextFont>(first).map(|f| f.font_size),
        Some(FontSize::Px(13.0))
    );

    run.assert_ran();
}

/// A long log shows its newest 50 entries, and counts the rest.
#[test]
fn the_edit_log_panel_shows_the_newest_entries() {
    let port = free_port();
    let _game = start_dodge(port);
    let mut run = Run::edit_log("long");
    attach(&mut run.editor().editor, port);
    for i in 0..52 {
        run.line(&format!("set #score Transform.translation.0 {i}"));
    }
    let lines = run.log_lines_once(|l| first(l, "52 edits, newest first"));
    assert_eq!(lines.len(), 52, "{lines:?}");
    assert_eq!(
        lines[1].0,
        "52 applied #score Transform.translation.0: 50.0 -> 51"
    );
    assert!(lines[50].0.starts_with("3 applied "), "{lines:?}");
    assert_eq!(lines[51].0, "2 earlier not shown");
}
