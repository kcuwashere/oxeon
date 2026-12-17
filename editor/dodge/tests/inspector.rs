//! The inspector panel (`editor/examples/inspector`), an example plugin,
//! against dodge: installed from its folder as a user installs it, run by
//! the editor's app headless, its rows read from the app's world as the
//! user selects entities, edits one (on the command line, with the
//! panel's buttons and by typing in its text fields) and detaches.

mod common;

use std::time::{Duration, Instant};

use bevy::input::ButtonState;
use bevy::input::keyboard::{Key, KeyCode, KeyboardInput};
use bevy::prelude::*;
use oxeon_editor_app::text_field::{self, TextField};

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
    // line per number. (A string, a number or a bool is in a text field:
    // a string unquoted.)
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
    assert_eq!(after("Name"), ["  Score"]);
    assert_eq!(after("StableId"), ["  score"]);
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
        lines.contains(&("  Points".to_owned(), theme.text)),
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

/// The text field on the panel's line `text`.
fn field(run: &mut Run, text: &str) -> Entity {
    let row = run.line_entity(PANEL, text);
    let world = run.app.world();
    world
        .get::<Children>(row)
        .into_iter()
        .flatten()
        .copied()
        .find(|c| world.get::<TextField>(*c).is_some())
        .unwrap_or_else(|| panic!("{text:?} has no field"))
}

/// Focuses the field on line `text` (as a click does), takes its text
/// back with Backspace, types `typed` and presses Enter.
fn type_in(run: &mut Run, text: &str, typed: &str) {
    let field = field(run, text);
    assert!(text_field::focus(run.app.world_mut(), field));
    run.frames(1);
    let key = |logical_key: Key, text: Option<&str>| KeyboardInput {
        key_code: KeyCode::KeyA,
        logical_key,
        state: ButtonState::Pressed,
        text: text.map(Into::into),
        repeat: false,
        window: Entity::PLACEHOLDER,
    };
    let old = run
        .app
        .world()
        .get::<TextField>(field)
        .unwrap()
        .value
        .clone();
    let world = run.app.world_mut();
    for _ in old.chars() {
        world.write_message(key(Key::Backspace, Some("\x08")));
    }
    for c in typed.chars() {
        let c = c.to_string();
        world.write_message(key(Key::Character(c.as_str().into()), Some(&c)));
    }
    run.frames(1);
    // The panel isn't made again while the field is typed in.
    assert_eq!(text_field::focused(run.app.world()), Some(field));
    run.app
        .world_mut()
        .write_message(key(Key::Enter, Some("\r")));
    run.frames(1);
}

/// `type_in` until `done`, within a few seconds: the plugin's calls that
/// frame may have spent the editor's per-frame time (a loaded machine), and
/// then the edit is refused with `too_slow` and shown as such; the field is
/// typed in again, the way a person would.
fn type_until(run: &mut Run, text: &str, typed: &str, done: impl Fn(&mut Run) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if run.lines(PANEL).iter().any(|(t, _)| t == text) {
            type_in(run, text, typed);
            loop {
                if done(run) {
                    return;
                }
                let lines = run.lines(PANEL);
                if lines
                    .first()
                    .is_some_and(|(t, _)| t.starts_with("too_slow: "))
                {
                    break;
                }
                assert!(
                    Instant::now() < deadline,
                    "not done: {lines:?} {:?} {:?}",
                    run.reports,
                    run.logs
                );
                run.frames(1);
            }
        }
        assert!(
            Instant::now() < deadline,
            "{text:?} not shown: {:?} {:?}",
            run.reports,
            run.logs
        );
        run.frames(1);
    }
}

fn bad_value(run: &mut Run) -> bool {
    run.lines(PANEL)
        .first()
        .is_some_and(|(t, _)| t.starts_with("bad_value: "))
}

fn log_len(run: &mut Run, n: usize) -> bool {
    run.line(":log").as_array().unwrap().len() == n
}

/// Runs frames until the panel's lines hold `done`, within a few seconds.
fn shown(run: &mut Run, done: impl Fn(&[(String, Color)]) -> bool) -> Vec<(String, Color)> {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let lines = run.lines(PANEL);
        if done(&lines) {
            return lines;
        }
        assert!(
            Instant::now() < deadline,
            "not shown: {lines:?} {:?} {:?}",
            run.reports,
            run.logs
        );
        run.frames(1);
    }
}

/// With `edit`, a value typed in its field and Enter writes it through
/// the edit log (`world.set`): a number, a string and a bool; one that isn't of
/// the value's kind is shown as an error, and not sent.
#[test]
fn typing_in_the_inspectors_fields_edits_values() {
    let port = free_port();
    let _game = start_dodge(port);
    let mut run = Run::start("inspector-type", &[(example("inspector"), "edit")]);
    attach(&mut run.editor().editor, port);
    run.line(":select #score");
    shown(&mut run, |l| first(l, "Score #score"));
    let y = score_y(&mut run);
    // (The field holds what was typed at once; the edit is the next
    // refresh's.)
    type_until(&mut run, &format!("  translation.1: {y}"), "7.5", |r| {
        log_len(r, 1)
    });
    let log = run.line(":log");
    shown(&mut run, |l| {
        l.iter().any(|(t, _)| t == "  translation.1: 7.5")
    });
    assert_eq!(score_y(&mut run), Value::from(7.5));
    assert_eq!(log.as_array().unwrap().len(), 1, "{log}");
    assert_eq!(log[0]["field"], "translation.1", "{log}");

    // Not a number: the panel says so, nothing is written.
    type_until(&mut run, "  translation.1: 7.5", "high", bad_value);
    let lines = run.lines(PANEL);
    assert_eq!(lines[0].0, "bad_value: `high` isn't a number", "{lines:?}");
    assert_eq!(lines[0].1, run.theme().warning);
    assert_eq!(score_y(&mut run), Value::from(7.5));
    assert_eq!(run.line(":log").as_array().unwrap().len(), 1);

    // A string, typed unquoted.
    type_until(&mut run, "  Score", "Points", |r| log_len(r, 2));
    shown(&mut run, |l| first(l, "Points #score"));
    run.line(":revert 2");
    shown(&mut run, |l| first(l, "Score #score"));

    // A bool: `true` or `false`, nothing else.
    run.line(":select #camera");
    shown(&mut run, |l| first(l, "Camera #camera"));
    type_until(&mut run, "  is_active: true", "yes", bad_value);
    let lines = run.lines(PANEL);
    assert_eq!(lines[0].0, "bad_value: `yes` isn't `true` or `false`");
    type_until(&mut run, "  is_active: true", "true", |r| log_len(r, 3));
    let log = run.line(":log");
    assert_eq!(log[2]["field"], "is_active", "{log}");
    assert_eq!(log[2]["new"], true, "{log}");
    run.assert_ran();
}
