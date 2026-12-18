//! The command line taking keys, and the centre showing its lines and
//! answers (docs/editor/API.md, "The command line" and "UI"), headless: the
//! keys are Bevy's `KeyboardInput` messages, as a window gives them, and
//! the centre's lines are read from the world.

use bevy::input::ButtonState;
use bevy::input::keyboard::{Key, KeyCode, KeyboardInput};
use bevy_app::App;
use bevy_color::Color;
use bevy_ecs::prelude::*;
use bevy_text::{TextColor, TextSpan};
use bevy_ui::widget::Text;
use oxeon::HiddenFromMods;
use oxeon_editor::Editor;
use oxeon_editor_app::command_line::{Clipboard, MAX_ANSWER_LINES, MAX_CENTRE_LINES, Pasting};
use oxeon_editor_app::{CommandLine, Core, Frame, Styled, Theme};
use serde_json::json;

fn start() -> App {
    let mut app = oxeon_editor_app::app(Editor::new());
    app.finish();
    app.cleanup();
    app.update();
    app
}

fn key(logical_key: Key, text: Option<&str>) -> KeyboardInput {
    KeyboardInput {
        key_code: KeyCode::KeyA,
        logical_key,
        state: ButtonState::Pressed,
        text: text.map(Into::into),
        repeat: false,
        window: Entity::PLACEHOLDER,
    }
}

/// Presses `keys` in one frame: each character typed, `\n` Enter, `\x1b`
/// Escape, `\x08` Backspace, `↑`, `↓` and `←` the arrows.
fn press(app: &mut App, keys: &str) {
    for c in keys.chars() {
        let text = c.to_string();
        let key = match c {
            '\n' => key(Key::Enter, Some("\r")),
            '\x1b' => key(Key::Escape, Some("\x1b")),
            '\x08' => key(Key::Backspace, Some("\x08")),
            '↑' => key(Key::ArrowUp, None),
            '↓' => key(Key::ArrowDown, None),
            '←' => key(Key::ArrowLeft, None),
            _ => key(Key::Character(text.as_str().into()), Some(&text)),
        };
        app.world_mut().write_message(key);
    }
    app.update();
}

/// The command line's text and its cursor's.
fn command_line(app: &App) -> (String, String) {
    let frame = app.world().resource::<Frame>();
    let world = app.world();
    (
        world.get::<Text>(frame.command_line).unwrap().0.clone(),
        world.get::<TextSpan>(frame.cursor).unwrap().0.clone(),
    )
}

/// The centre's lines, oldest first, with how each is styled.
fn centre(app: &App) -> Vec<(String, Styled)> {
    let world = app.world();
    let frame = world.resource::<Frame>();
    let lines: Vec<Entity> = world.resource::<CommandLine>().lines().collect();
    let children: Vec<Entity> = world
        .get::<Children>(frame.centre)
        .map(|c| c.to_vec())
        .unwrap_or_default();
    assert_eq!(lines, children, "the centre's nodes are its lines");
    lines
        .into_iter()
        .map(|e| {
            assert!(world.get::<HiddenFromMods>(e).is_some());
            (
                world.get::<Text>(e).unwrap().0.clone(),
                *world.get::<Styled>(e).unwrap(),
            )
        })
        .collect()
}

fn owned(lines: &[(&str, Styled)]) -> Vec<(String, Styled)> {
    lines.iter().map(|(t, s)| ((*t).to_owned(), *s)).collect()
}

/// The command line shows its cursor as the character at it, inverted,
/// between the text before it and the rest; Ctrl+V pastes there from the
/// app's clipboard, as one line.
#[test]
fn the_cursor_shows_where_it_is_and_a_paste_goes_there() {
    struct Fixed;
    impl Clipboard for Fixed {
        fn text(&mut self) -> Option<String> {
            Some("ne\nl".into())
        }
    }
    let mut app = start();
    app.insert_resource(Pasting(Box::new(Fixed)));
    let spans = |app: &App| {
        let frame = app.world().resource::<Frame>();
        let after = app.world().get::<TextSpan>(frame.after_cursor).unwrap();
        (command_line(app), after.0.clone())
    };
    press(&mut app, ":pas←←");
    assert_eq!(spans(&app), ((":p".into(), "a".into()), "s".into()));
    for message in [
        key(Key::Control, None),
        key(Key::Character("v".into()), Some("\u{16}")),
        KeyboardInput {
            state: ButtonState::Released,
            ..key(Key::Control, None)
        },
    ] {
        app.world_mut().write_message(message);
    }
    app.update();
    assert_eq!(spans(&app), ((":pne l".into(), "a".into()), "s".into()));
    press(&mut app, "\x1b");
    assert_eq!(spans(&app), ((String::new(), String::new()), String::new()));
}

/// `:` starts a line, typed keys add to it, Enter runs it: the centre
/// shows it as typed and its answer, and the command line is empty again.
#[test]
fn a_typed_line_runs_on_enter_and_its_answer_shows_in_the_centre() {
    let mut app = start();
    assert_eq!(command_line(&app), (String::new(), String::new()));
    assert!(centre(&app).is_empty());
    // Keys before `:` type nothing.
    press(&mut app, "panels\n");
    assert_eq!(command_line(&app), (String::new(), String::new()));
    press(&mut app, ":pan");
    assert_eq!(command_line(&app), (":pan".into(), " ".into()));
    press(&mut app, "els\n");
    assert_eq!(command_line(&app), (String::new(), String::new()));
    assert_eq!(
        centre(&app),
        owned(&[(":panels", Styled::Typed), ("[]", Styled::Answer)])
    );
    // An error shows with its code, and the next line runs.
    press(&mut app, ":nothing here\n:hide\n");
    assert_eq!(
        centre(&app)[2..],
        owned(&[
            (":nothing here", Styled::Typed),
            (
                "error[unknown_command]: no command `nothing`",
                Styled::Error
            ),
            (":hide", Styled::Typed),
            (
                "error[bad_argument]: usage: core.hide <panel>",
                Styled::Error
            ),
        ])[..]
    );
    // An answer of more than one line shows a line at a time, as on
    // standard output.
    press(&mut app, ":help hide\n");
    let answer = app
        .world_mut()
        .resource_mut::<Core>()
        .editor
        .run_line("help hide")
        .unwrap();
    let pretty = serde_json::to_string_pretty(&answer).unwrap();
    let shown: Vec<String> = centre(&app)[7..].iter().map(|(t, _)| t.clone()).collect();
    assert_eq!(shown, pretty.lines().collect::<Vec<_>>());
}

/// What a game or a plugin wrote shows in the centre as one line, its
/// hidden characters escaped: an answer holding a right-to-left override
/// can't pass for other text. (A panel's title can't hold one.)
#[test]
fn a_plugins_or_games_text_shows_its_hidden_characters_escaped() {
    let mut app = start();
    let plugin = oxeon_editor::Plugin::new("spoof", []);
    let mut core = app.world_mut().resource_mut::<Core>();
    assert_eq!(
        core.editor
            .call_json_as(
                &plugin,
                json!({ "call": "ui.panel", "name": "main", "title": "Left\u{202e}thgir", "dock": "left" }),
            )
            .unwrap_err()
            .code,
        "bad_argument"
    );
    // A command's answer, as a game's or a plugin's would be.
    let spec = oxeon_editor::CommandSpec {
        name: "spoof.main".into(),
        summary: "Spoofs.".into(),
        args: vec![],
    };
    core.editor
        .register(spec, Box::new(|_, _| Ok(json!("Left\u{202e}thgir"))))
        .unwrap();
    press(&mut app, ":spoof.main\n");
    let shown: Vec<String> = centre(&app).into_iter().map(|(t, _)| t).collect();
    assert!(
        shown.iter().any(|l| l.contains("Left\\u{202e}thgir")),
        "{shown:?}"
    );
    assert!(!shown.iter().any(|l| l.contains('\u{202e}')), "{shown:?}");
}

/// Escape drops the line; Backspace takes back a character, and the line
/// once it's empty. Neither runs anything.
#[test]
fn escape_and_backspace_drop_the_line() {
    let mut app = start();
    press(&mut app, ":panels\x1b");
    assert_eq!(command_line(&app), (String::new(), String::new()));
    press(&mut app, ":pa\x08");
    assert_eq!(command_line(&app).0, ":p");
    press(&mut app, "\x08\x08");
    assert_eq!(command_line(&app), (String::new(), String::new()));
    // An empty line runs nothing.
    press(&mut app, ":  \n");
    assert!(centre(&app).is_empty());
    assert!(app.world().resource::<CommandLine>().history.is_empty());
}

/// Up and Down go through the lines run, and back to what was typed.
#[test]
fn up_and_down_go_through_the_lines_run() {
    let mut app = start();
    press(&mut app, ":panels\n:help hide\n:he");
    press(&mut app, "↑");
    assert_eq!(command_line(&app).0, ":help hide");
    press(&mut app, "↑↑");
    assert_eq!(command_line(&app).0, ":panels");
    press(&mut app, "↓↓");
    assert_eq!(command_line(&app).0, ":he");
    press(&mut app, "↑\n");
    assert_eq!(centre(&app).last().unwrap().1, Styled::Answer);
    assert_eq!(
        app.world().resource::<CommandLine>().history,
        ["panels", "help hide"]
    );
}

/// The centre keeps the newest lines, and cuts a long answer.
#[test]
fn the_centre_keeps_the_newest_lines_and_cuts_long_answers() {
    let mut app = start();
    // The user's panels: `:panels` lists them, several lines each.
    for i in 0..40 {
        app.world_mut()
            .resource_mut::<Core>()
            .editor
            .call_json(json!({ "call": "ui.panel", "name": format!("user.p{i}"), "title": "P", "dock": "left" }))
            .unwrap();
    }
    let panels = app
        .world_mut()
        .resource_mut::<Core>()
        .editor
        .run_line("panels")
        .unwrap();
    let panel_lines = serde_json::to_string_pretty(&panels)
        .unwrap()
        .lines()
        .count();
    assert!(panel_lines > MAX_ANSWER_LINES, "{panel_lines}");
    press(&mut app, ":panels\n");
    let lines = centre(&app);
    assert_eq!(lines.len(), 1 + MAX_ANSWER_LINES + 1);
    assert_eq!(
        lines.last().unwrap(),
        &(
            format!("... and {} more lines", panel_lines - MAX_ANSWER_LINES),
            Styled::Typed
        )
    );
    let first = app
        .world()
        .resource::<CommandLine>()
        .lines()
        .next()
        .unwrap();
    // Two lines each: the line and its error.
    press(&mut app, &":hide\n".repeat(MAX_CENTRE_LINES / 2));
    let lines = centre(&app);
    assert_eq!(lines.len(), MAX_CENTRE_LINES);
    assert_eq!(lines[0], (":hide".into(), Styled::Typed));
    assert!(app.world().get_entity(first).is_err(), "the oldest went");
}

/// The centre's lines take the theme's colours, and change with it.
#[test]
fn the_centres_lines_follow_the_theme() {
    let mut app = start();
    press(&mut app, ":panels\n:nope\n");
    let tokens = json!({
        "surface": "#fafafa", "surface_raised": "#eeeeee", "text": "#1a1a1a",
        "text_muted": "#595959", "accent": "#0b5cad", "selection": "#cce0ff",
        "warning": "#7a4d00", "error": "#b00020", "border": "#c0c0c0",
        "space": [3.0, 6.0, 12.0, 24.0], "font_size_small": 13.0, "font_size": 15.0,
        "font_size_large": 20.0, "line_height": 1.5
    });
    let colours = |app: &App| {
        let lines: Vec<Entity> = app.world().resource::<CommandLine>().lines().collect();
        lines
            .iter()
            .map(|&e| app.world().get::<TextColor>(e).unwrap().0)
            .collect::<Vec<Color>>()
    };
    let before = app.world().resource::<Theme>().clone();
    assert_eq!(
        colours(&app),
        [
            before.text_muted,
            before.text,
            before.text_muted,
            before.error
        ]
    );
    app.world_mut()
        .resource_mut::<Core>()
        .editor
        .call_json(json!({ "call": "theme.define", "name": "mine.light", "tokens": tokens }))
        .unwrap();
    press(&mut app, ":theme mine.light\n");
    // (The theme's resource is written at the next frame's start.)
    app.update();
    let after = app.world().resource::<Theme>().clone();
    assert_eq!(after.name, "mine.light");
    assert_eq!(
        colours(&app)[..4],
        [after.text_muted, after.text, after.text_muted, after.error]
    );
}
